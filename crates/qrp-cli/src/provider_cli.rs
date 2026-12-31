//! `quantsdig provider status|doctor|install|start|stop|history|data`: the providers of the running Service
//! (docs/spec/provider.md §10.1; `history`: §3.3; `data`: §3.4). Maintenance, not an operation and not an MCP tool.
//!
//! The same work as the screen's: each command calls the Service's `/api/providers/…`. `install` and
//! `start` need `--yes` (the user has seen what is fetched and placed, as the approval screen shows it).

use std::io::Write;

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::explore::service_json;

/// What follows `quantsdig provider` in the usage and in `quantsdig help` (one text for both, so that a verb added here is in the help).
macro_rules! synopsis {
    () => {
        "status [<name>] | doctor <name> | install <name> --yes | start <name> --yes | stop <name> | history <name> [<market> <dataset> <symbol> [--from <instant>] [--to <instant>] [--yes [--terms-ok]]] | data <name> [<dataset> [--period-from <period>] [--period-to <period>] [--yes [--terms-ok]]]"
    };
}
pub const SYNOPSIS: &str = synopsis!();
pub const USAGE: &str = concat!("usage: quantsdig provider ", synopsis!());

pub fn run(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let say = |e: std::io::Error| Error::Io("write".into(), e);
    let call = |method: &str, path: &str, body: Option<Value>| {
        service_json(method, path, body.as_ref()).map_err(Error::Op)
    };
    match args {
        ["status"] => {
            let list = call("GET", "/api/providers", None)?;
            let rows = list["providers"].as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                writeln!(out, "providers: none placed").map_err(say)?;
            }
            for row in &rows {
                writeln!(out, "{}", status_line(row)).map_err(say)?;
            }
            for issue in list["issues"].as_array().into_iter().flatten() {
                writeln!(out, "issue: {issue}").map_err(say)?;
            }
            Ok(())
        }
        ["status", name] => {
            let row = call("GET", "/api/providers", None)?["providers"]
                .as_array()
                .and_then(|rows| rows.iter().find(|r| r["name"] == *name).cloned())
                .ok_or_else(|| Error::Op(format!("no such provider: {name}")))?;
            writeln!(out, "{}", status_line(&row)).map_err(say)
        }
        ["doctor", name] => {
            let report = call(
                "POST",
                &format!("/api/providers/{name}/doctor"),
                Some(json!({})),
            )?;
            for item in report["items"].as_array().into_iter().flatten() {
                let mark = match item["result"].as_str() {
                    Some("found") => "見つかった",
                    Some("missing") => "見つからない",
                    _ => "分からない",
                };
                writeln!(
                    out,
                    "[{mark}] {}: {}",
                    item["item"].as_str().unwrap_or(""),
                    item["fact"].as_str().unwrap_or("")
                )
                .map_err(say)?;
            }
            Ok(())
        }
        [verb @ ("install" | "start"), name, rest @ ..] => {
            if rest != ["--yes"] {
                return Err(Error::Op(format!(
                    "`{verb}` needs --yes (after you have seen what it fetches and places on the approval screen). {USAGE}"
                )));
            }
            let row = call(
                "POST",
                &format!("/api/providers/{name}/{verb}"),
                Some(json!({"human_confirmed": true})),
            )?;
            writeln!(out, "{}", status_line(&row)).map_err(say)
        }
        ["stop", name] => {
            let row = call(
                "POST",
                &format!("/api/providers/{name}/stop"),
                Some(json!({})),
            )?;
            writeln!(out, "{}", status_line(&row)).map_err(say)
        }
        ["history", name] => {
            let list = call(
                "POST",
                &format!("/api/providers/{name}/history"),
                Some(json!({})),
            )?;
            let rows = list["datasets"].as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                writeln!(out, "datasets: none declared").map_err(say)?;
            }
            for row in &rows {
                writeln!(out, "{}", dataset_line(row)).map_err(say)?;
            }
            Ok(())
        }
        ["history", name, market, id, symbol, rest @ ..] => {
            let mut body = json!({"market": market, "id": id, "symbol": symbol});
            let (mut fetch, mut rest) = (false, rest);
            loop {
                rest = match rest {
                    [] => break,
                    [key @ ("--from" | "--to"), value, more @ ..] => {
                        body[&key[2..]] = json!(value);
                        more
                    }
                    ["--yes", more @ ..] => {
                        fetch = true;
                        more
                    }
                    ["--terms-ok", more @ ..] => {
                        body["terms_confirmed"] = json!(true);
                        more
                    }
                    _ => return Err(Error::Op(USAGE.into())),
                };
            }
            let path = format!("/api/providers/{name}/history");
            if !fetch {
                // The plan only: nothing is asked of the source and nothing is stored.
                let plan = call("POST", &path, Some(body))?;
                return writeln!(out, "{}", plan_line(&plan)).map_err(say);
            }
            body["fetch"] = json!(true);
            body["human_confirmed"] = json!(true);
            let (mut calls, mut rows, mut crossed) = (0, 0, 0);
            loop {
                let batch = call("POST", &path, Some(body.clone()))?;
                calls += batch["calls"].as_u64().unwrap_or(0);
                rows += batch["rows"].as_u64().unwrap_or(0);
                crossed += batch["ask_below_bid"].as_u64().unwrap_or(0);
                let through = batch["through"].as_str().unwrap_or("").to_owned();
                if batch["done"] == json!(true) {
                    let waiting = if batch["waiting_final"] == json!(true) {
                        "(その先はまだ確定していない)"
                    } else {
                        ""
                    };
                    return writeln!(
                        out,
                        "取り込んだ: {through} まで{waiting}  要求 {calls} 回  {rows} 行  終値で ASK < BID の足 {crossed} 本"
                    )
                    .map_err(say);
                }
                eprintln!("quantsdig: {through} まで  要求 {calls} 回  {rows} 行");
                // The next batch goes on from where this one ended.
                body["from"] = json!(through);
            }
        }
        ["data", name] => {
            let list = call(
                "POST",
                &format!("/api/providers/{name}/data"),
                Some(json!({})),
            )?;
            let rows = list["datasets"].as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                writeln!(out, "datasets: none declared").map_err(say)?;
            }
            for row in &rows {
                writeln!(out, "{}", data_line(row)).map_err(say)?;
            }
            Ok(())
        }
        ["data", name, id, rest @ ..] => {
            let mut body = json!({"id": id});
            let (mut fetch, mut rest) = (false, rest);
            loop {
                rest = match rest {
                    [] => break,
                    [key @ ("--period-from" | "--period-to"), value, more @ ..] => {
                        body[key[2..].replace('-', "_")] = json!(value);
                        more
                    }
                    ["--yes", more @ ..] => {
                        fetch = true;
                        more
                    }
                    ["--terms-ok", more @ ..] => {
                        body["terms_confirmed"] = json!(true);
                        more
                    }
                    _ => return Err(Error::Op(USAGE.into())),
                };
            }
            let path = format!("/api/providers/{name}/data");
            if !fetch {
                // The plan only: nothing is asked of the source and nothing is stored.
                let plan = call("POST", &path, Some(body))?;
                return writeln!(out, "{}", data_plan_line(&plan)).map_err(say);
            }
            body["fetch"] = json!(true);
            body["human_confirmed"] = json!(true);
            let (mut calls, mut rows, mut same, mut held) = (0, 0, 0, 0);
            loop {
                let batch = call("POST", &path, Some(body.clone()))?;
                let count = |key: &str| batch[key].as_u64().unwrap_or(0);
                calls += count("calls");
                rows += count("rows");
                same += count("same");
                held += count("held");
                if batch["done"] == json!(true) {
                    return writeln!(
                        out,
                        "取り込んだ: {}  要求 {calls} 回  足した行 {rows}  同じ値で足さなかった行 {same}  公表時刻が無く読まない行 {held}",
                        batch["relation"].as_str().unwrap_or("")
                    )
                    .map_err(say);
                }
                eprintln!("quantsdig: 要求 {calls} 回  足した行 {rows}");
                // A period read by hand goes on from where this batch stopped; without a
                // period the Service keeps the place.
                if !batch["next_cursor"].is_null() {
                    body["cursor"] = batch["next_cursor"].clone();
                }
            }
        }
        _ => Err(Error::Op(USAGE.into())),
    }
}

/// One dataset of `spec.data` as declared, with the relation it becomes or why it is not
/// used.
fn data_line(row: &Value) -> String {
    let text = |value: &Value| value.as_str().unwrap_or("宣言なし").to_owned();
    let fields: Vec<String> = row["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|field| {
            format!(
                "{}:{}",
                field["name"].as_str().unwrap_or(""),
                field["type"].as_str().unwrap_or("")
            )
        })
        .collect();
    let end = match row["relation"].as_str() {
        Some(relation) => format!("取り込み先 {relation}"),
        None => format!(
            "取り込まない ({}: {})",
            row["not_used"]["code"].as_str().unwrap_or(""),
            row["not_used"]["fact"].as_str().unwrap_or("")
        ),
    };
    format!(
        "{} v{}  形 {}  対象 {}  期間 {}({})  値 {}  公表時刻 {}  暗号化 {}  access {}  保存 {}  {end}",
        row["id"].as_str().unwrap_or(""),
        row["schema_version"],
        row["shape"].as_str().unwrap_or(""),
        text(&row["entity"]["kind"]),
        text(&row["period"]["kind"]),
        text(&row["period"]["frequency"]),
        if fields.is_empty() {
            "宣言なし".to_owned()
        } else {
            fields.join("・")
        },
        if row["publication"]["stamped"] == json!(true) {
            "あり"
        } else {
            "なし"
        },
        if row["sealed"] == json!(true) {
            "する"
        } else {
            "しない"
        },
        text(&row["access"]),
        text(&row["storable"]["value"]),
    )
}

/// The plan of a dataset of `spec.data`: where it goes and what is stored. The number of
/// calls is not known before the source answers.
fn data_plan_line(plan: &Value) -> String {
    let stored = match plan["stored_rows"].as_u64().unwrap_or(0) {
        0 => "なし".to_owned(),
        rows => format!("{rows} 行"),
    };
    let terms = match plan["storable"]["value"].as_str() {
        Some("YES") => "可".to_owned(),
        Some("CONDITIONAL") if plan["terms_confirmed"] == json!(true) => {
            "条件つき(確認済み)".to_owned()
        }
        Some("CONDITIONAL") => format!(
            "条件つき(未確認: {}。取り込みには --terms-ok)",
            plan["storable"]["conditions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("・")
        ),
        other => format!("不可({})", other.unwrap_or("宣言なし")),
    };
    let sealing = if plan["sealing_off"] == json!(true) {
        "  暗号化がオフなので取り込めない(SEALING_OFF)"
    } else {
        ""
    };
    format!(
        "計画: 取り込み先 {}  保存済み {stored}  {}  保存 {terms}{sealing}  (取り込むには --yes)",
        plan["relation"].as_str().unwrap_or(""),
        if plan["by_hand"] == json!(true) {
            "言われた期間を読み直す"
        } else if plan["continues"] == json!(true) {
            "前回の続きから"
        } else {
            "最初から"
        },
    )
}

/// One dataset as declared, with the relation it goes to or why it is not used.
fn dataset_line(row: &Value) -> String {
    let list = |value: &Value| {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("・")
            })
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "宣言なし".to_owned())
    };
    let grains = row["granularity"]
        .as_object()
        .map(|grains| {
            grains
                .iter()
                .map(|(name, grain)| match grain["from"].as_str() {
                    Some(from) => format!("{name}({from}〜)"),
                    None => name.clone(),
                })
                .collect::<Vec<_>>()
                .join("・")
        })
        .unwrap_or_default();
    let usage = match row["relation"].as_str() {
        Some(relation) => format!("取り込み先 {relation}"),
        None => format!(
            "取り込まない ({}: {})",
            row["not_used"]["code"].as_str().unwrap_or(""),
            row["not_used"]["fact"].as_str().unwrap_or("")
        ),
    };
    format!(
        "{} {}  形 {}  足 {}  側 {}  銘柄 {}  access {}  保存 {}  {usage}",
        row["market"].as_str().unwrap_or(""),
        row["id"].as_str().unwrap_or(""),
        row["shape"].as_str().unwrap_or(""),
        grains,
        list(&row["sides"]),
        list(&row["symbols"]),
        row["access"].as_str().unwrap_or("宣言なし"),
        row["storable"]["value"].as_str().unwrap_or(""),
    )
}

/// The plan of a period: counts as declared, unknown where the provider states none.
fn plan_line(plan: &Value) -> String {
    let count = |value: &Value, unit: &str| match value.as_u64() {
        Some(n) => format!("{n} {unit}"),
        None => "不明(宣言なし)".to_owned(),
    };
    let terms = match plan["storable"]["value"].as_str() {
        Some("CONDITIONAL") if plan["terms_confirmed"] == json!(true) => {
            "条件つき(確認済み)".to_owned()
        }
        Some("CONDITIONAL") => format!(
            "条件つき(未確認: {}。取り込みには --terms-ok)",
            plan["storable"]["conditions"]
                .as_array()
                .map(|c| c
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("・"))
                .unwrap_or_default()
        ),
        Some(other) => other.to_owned(),
        None => String::new(),
    };
    format!(
        "計画: {} から {} まで  要求 {}  所要 {}  取り込み先 {}  保存済み {}  保存 {terms}  (取り込むには --yes)",
        plan["from"].as_str().unwrap_or(""),
        plan["to"].as_str().unwrap_or(""),
        count(&plan["calls"], "回"),
        count(&plan["seconds"], "秒"),
        plan["relation"].as_str().unwrap_or(""),
        plan["stored_through"].as_str().unwrap_or("なし"),
    )
}

/// One line of facts: the approval, the preparation (when declared) and the connection are separate.
fn status_line(row: &Value) -> String {
    let prepared = match row["prepared"].as_bool() {
        Some(true) => "済み",
        Some(false) => "未",
        None => "宣言なし",
    };
    let connection = &row["connection"];
    let reason = connection["reason"]["code"]
        .as_str()
        .map(|code| {
            format!(
                " ({code}: {})",
                connection["reason"]["message"].as_str().unwrap_or("")
            )
        })
        .unwrap_or_default();
    format!(
        "{}  版 {}  承認 {}  準備 {}  接続 {}{reason}",
        row["name"].as_str().unwrap_or(""),
        row["version"].as_str().unwrap_or(""),
        row["approval"].as_str().unwrap_or(""),
        prepared,
        connection["state"].as_str().unwrap_or("")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_line_keeps_approval_preparation_and_connection_apart() {
        let row = json!({"name": "ibkr", "version": "0.5.1", "approval": "APPROVED", "prepared": false,
            "connection": {"state": "DISABLED", "reason": {"code": "NOT_PREPARED", "message": "準備(install)が済んでいません"}}});
        assert_eq!(
            status_line(&row),
            "ibkr  版 0.5.1  承認 APPROVED  準備 未  接続 DISABLED (NOT_PREPARED: 準備(install)が済んでいません)"
        );
        let plain = json!({"name": "m", "version": "1", "approval": "UNAPPROVED", "prepared": null,
            "connection": {"state": "DISABLED"}});
        assert!(status_line(&plain).contains("準備 宣言なし  接続 DISABLED"));
    }

    #[test]
    fn install_and_start_need_yes_and_unknown_words_show_the_usage() {
        let mut out = Vec::new();
        for args in [
            vec!["install", "x"],
            vec!["start", "x"],
            vec!["install", "x", "-y"],
        ] {
            let error = run(&args, &mut out).unwrap_err().to_string();
            assert!(error.contains("--yes"), "{error}");
        }
        let error = run(&["wat"], &mut out).unwrap_err().to_string();
        assert!(error.contains("usage: quantsdig provider"), "{error}");
    }
    #[test]
    fn a_dataset_and_a_plan_are_one_line_of_declared_facts() {
        let used = json!({"market": "FX", "id": "fx.m1", "shape": "bar",
            "granularity": {"MIN1": {"from": "2023-10-28T00:00:00Z"}}, "sides": ["BID", "ASK"],
            "symbols": ["USD_JPY"], "access": "GRANTED", "storable": {"value": "CONDITIONAL"},
            "relation": "fx_bar_m1"});
        assert_eq!(
            dataset_line(&used),
            "FX fx.m1  形 bar  足 MIN1(2023-10-28T00:00:00Z〜)  側 BID・ASK  銘柄 USD_JPY  access GRANTED  保存 CONDITIONAL  取り込み先 fx_bar_m1"
        );
        let unused = json!({"market": "US", "id": "eq.d1", "shape": "bar", "granularity": {"DAY": {}},
            "sides": ["TRADE"], "symbols": null, "access": null, "storable": {"value": "UNDECLARED"},
            "not_used": {"code": "GRANULARITY_NOT_USED", "fact": "x"}});
        let line = dataset_line(&unused);
        assert!(line.contains("銘柄 宣言なし  access 宣言なし"), "{line}");
        assert!(
            line.ends_with("取り込まない (GRANULARITY_NOT_USED: x)"),
            "{line}"
        );
        let plan = json!({"from": "a", "to": "b", "calls": 3, "seconds": null, "relation": "fx_bar_m1",
            "stored_through": null, "terms_confirmed": false,
            "storable": {"value": "CONDITIONAL", "conditions": ["c1", "c2"]}});
        assert_eq!(
            plan_line(&plan),
            "計画: a から b まで  要求 3 回  所要 不明(宣言なし)  取り込み先 fx_bar_m1  保存済み なし  保存 条件つき(未確認: c1・c2。取り込みには --terms-ok)  (取り込むには --yes)"
        );
        let declared = json!({"id": "alt.d1", "schema_version": 1, "shape": "series",
            "entity": {"kind": "instrument"}, "period": {"kind": "date", "frequency": "P1D"},
            "fields": [{"name": "visits", "type": "decimal"}, {"name": "open", "type": "boolean"}],
            "publication": {"stamped": true}, "sealed": true, "access": "GRANTED",
            "storable": {"value": "CONDITIONAL"}, "relation": "p.alt.d1.v1"});
        assert_eq!(
            data_line(&declared),
            "alt.d1 v1  形 series  対象 instrument  期間 date(P1D)  値 visits:decimal・open:boolean  公表時刻 あり  暗号化 する  access GRANTED  保存 CONDITIONAL  取り込み先 p.alt.d1.v1"
        );
        let unused = json!({"id": "t", "schema_version": 1, "shape": "x-table", "fields": [],
            "storable": {"value": "UNDECLARED"},
            "not_used": {"code": "SHAPE_NOT_USED", "fact": "x"}});
        assert!(
            data_line(&unused).ends_with("保存 UNDECLARED  取り込まない (SHAPE_NOT_USED: x)"),
            "{}",
            data_line(&unused)
        );
        let plan = json!({"relation": "p.alt.d1.v1", "stored_rows": 12, "continues": true,
            "by_hand": false, "terms_confirmed": false, "sealing_off": true,
            "storable": {"value": "CONDITIONAL", "conditions": ["c1"]}});
        assert_eq!(
            data_plan_line(&plan),
            "計画: 取り込み先 p.alt.d1.v1  保存済み 12 行  前回の続きから  保存 条件つき(未確認: c1。取り込みには --terms-ok)  暗号化がオフなので取り込めない(SEALING_OFF)  (取り込むには --yes)"
        );
        let mut out = Vec::new();
        let error = run(&["data", "x", "alt.d1", "--period-from"], &mut out);
        assert!(
            error
                .unwrap_err()
                .to_string()
                .contains("usage: quantsdig provider")
        );
        let error = run(
            &["history", "x", "FX", "fx.m1", "USD_JPY", "--from"],
            &mut out,
        );
        assert!(
            error
                .unwrap_err()
                .to_string()
                .contains("usage: quantsdig provider")
        );
    }
}
