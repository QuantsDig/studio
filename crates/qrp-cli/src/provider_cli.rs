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
        "status [<name>] | doctor <name> | install <name> --yes | start <name> --yes | stop <name> | history <name> [<market> <dataset> <symbol> [--from <instant>] [--to <instant>] [--yes [--terms-ok]]] | data <name> [<dataset> [--period-from <period>] [--period-to <period>] [--yes [--terms-ok] [--from-now] | --check]]"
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
            let (mut fetch, mut check, mut rest) = (false, false, rest);
            let (mut by_hand, mut from_now) = (false, false);
            loop {
                rest = match rest {
                    [] => break,
                    [key @ ("--period-from" | "--period-to"), value, more @ ..] => {
                        body[key[2..].replace('-', "_")] = json!(value);
                        by_hand = true;
                        more
                    }
                    ["--yes", more @ ..] => {
                        fetch = true;
                        more
                    }
                    ["--from-now", more @ ..] => {
                        // The period read again is read from now: earlier answers stay as they were.
                        body["from_now"] = json!(true);
                        from_now = true;
                        more
                    }
                    ["--check", more @ ..] => {
                        // Asks the source and compares; nothing is stored.
                        fetch = true;
                        check = true;
                        body["check"] = json!(true);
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
            if check && !by_hand {
                eprintln!(
                    "quantsdig: 期間を付けていないので、全範囲を読みます。{WHOLE_RANGE_TIME}"
                );
            }
            let (mut calls, mut rows, mut same, mut held) = (0, 0, 0, 0);
            let (mut checked, mut agree, mut differ, mut missing) = (0, 0, 0, 0);
            let mut examples: Vec<String> = Vec::new();
            // A check is read in several calls of the Service: each says the span of what it found, and the
            // read again covers all of them.
            let mut span = Value::Null;
            loop {
                let batch = call("POST", &path, Some(body.clone()))?;
                let count = |key: &str| batch[key].as_u64().unwrap_or(0);
                calls += count("calls");
                rows += count("rows");
                same += count("same");
                held += count("held");
                checked += count("checked");
                agree += count("agree");
                differ += count("differ");
                missing += count("missing");
                merge_span(&mut span, &batch["differ_span"]);
                for example in batch["examples"].as_array().into_iter().flatten() {
                    if examples.len() < 5 {
                        examples.push(format!(
                            "  {} {}  {}",
                            example["entity"].as_str().unwrap_or(""),
                            example["period"].as_str().unwrap_or(""),
                            match example["kind"].as_str() {
                                Some("missing") => "手元に無い",
                                _ => "手元と値が違う",
                            }
                        ));
                    }
                }
                if batch["done"] == json!(true) && check {
                    writeln!(
                        out,
                        "照合(何も保存していない): {}  要求 {calls} 回  突き合わせた鍵 {checked}  同じ {agree}  値が違う {differ}  手元に無い {missing}  聞いた範囲 {}",
                        batch["relation"].as_str().unwrap_or(""),
                        asked_text(&batch["asked"])
                    )
                    .map_err(say)?;
                    for line in &examples {
                        writeln!(out, "{line}").map_err(say)?;
                    }
                    if differ + missing > 0 {
                        for line in reread_lines(name, id, &span) {
                            writeln!(out, "{line}").map_err(say)?;
                        }
                    }
                    writeln!(out, "  {NOT_FOUND_NOTE}").map_err(say)?;
                    return Ok(());
                }
                if batch["done"] == json!(true) {
                    writeln!(
                        out,
                        "取り込んだ: {}  要求 {calls} 回  足した行 {rows}  同じ値で足さなかった行 {same}  公表時刻が無く読まない行 {held}",
                        batch["relation"].as_str().unwrap_or("")
                    )
                    .map_err(say)?;
                    for line in fetch_lines(name, id, &batch["asked"], rows, by_hand, from_now) {
                        writeln!(out, "{line}").map_err(say)?;
                    }
                    return Ok(());
                }
                if check {
                    eprintln!("quantsdig: 要求 {calls} 回  突き合わせた鍵 {checked}");
                } else {
                    eprintln!("quantsdig: 要求 {calls} 回  足した行 {rows}");
                }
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

/// The range a call asked the source for, as the Service said it (information, not a warning).
fn asked_text(asked: &Value) -> String {
    let side = |key: &str| asked[key].as_str().map(str::to_owned);
    match (
        side("from"),
        side("to"),
        asked["from_cursor"] == json!(true),
    ) {
        (None, None, true) => "前回の続きから".to_owned(),
        (None, None, false) => "提供元の返す範囲(期間の指定なし)".to_owned(),
        (from, to, _) => format!(
            "{} から {}",
            from.unwrap_or_else(|| "(指定なし)".into()),
            to.unwrap_or_else(|| "(指定なし)".into())
        ),
    }
}

/// How long a check over the whole of a file takes (measured with synthetic files on Linux: about 2000 rows a
/// request, and the pause of a second between requests that a provider with no declared rate gets).
const WHOLE_RANGE_TIME: &str =
    "約2000行ごとに要求1回で、目安は10万行で約1分、20万行で約2分10秒です(提供元の速さで変わります)";

/// What follows the line of an intake: how far back it asked (information), and, when it added no row (the
/// one answer that a change to an earlier period gives too), how to compare the earlier periods.
fn fetch_lines(
    name: &str,
    id: &str,
    asked: &Value,
    rows: u64,
    by_hand: bool,
    from_now: bool,
) -> Vec<String> {
    if by_hand {
        let mut lines = vec![format!("  聞いた範囲: {}", asked_text(asked))];
        if rows > 0 && !from_now {
            lines.push(
                "  読み直して入った値は公表時刻から読まれるので、その期間の過去の時点の答えが変わります。過去の答えを変えずに今から読ませるなら、同じ読み直しに --from-now を付けます"
                    .to_owned(),
            );
        }
        return lines;
    }
    let mut lines = Vec::new();
    match (asked["from"].as_str(), asked["from_cursor"] == json!(true)) {
        (Some(from), _) => lines.push(format!(
            "  確かめた範囲: {from} 以降だけです(それより前の期間は、この取り込みでは聞いていません)"
        )),
        (None, true) => lines.push(
            "  確かめた範囲: 前回の続きだけです(それより前は、この取り込みでは聞いていません)"
                .to_owned(),
        ),
        (None, false) => {
            lines.push("  確かめた範囲: 提供元の返す全範囲です".to_owned());
            return lines;
        }
    }
    if rows == 0 {
        lines.push(
            "  前の期間の値を直したなら、先に手元と突き合わせられます(何も保存しません。YYYY-MM-DD は、直した期間の日付と、その次の日に替えます。Windows のアプリ版では quantsdig をフルパスで打ちます):"
                .to_owned(),
        );
        lines.push(format!(
            "    quantsdig provider data {name} {id} --check --yes --period-from YYYY-MM-DD --period-to YYYY-MM-DD"
        ));
        lines.push(format!(
            "  期間を付けないと全範囲を読みます。{WHOLE_RANGE_TIME}"
        ));
    }
    lines
}

/// What a check does not find: a row that is shown and that the provider no longer tells is not counted (a check
/// compares what the provider tells; the calls of the Service keep nothing between them to know the rest).
const NOT_FOUND_NOTE: &str =
    "提供元で消した行は、この照合では見つかりません(取り込み済みの値として残ります)";

/// Folds the span a call of a check found into the span of all the calls: the first of the firsts, the last of
/// the lasts (and the day after it). A call that found nothing says `null`.
pub(crate) fn merge_span(all: &mut Value, part: &Value) {
    let Some(first) = part["from"].as_str() else {
        return;
    };
    if all.is_null() {
        *all = part.clone();
        return;
    }
    // Dates and UTC instants are written in a fixed width, so the text orders as the time does.
    if all["from"].as_str().is_none_or(|have| first < have) {
        all["from"] = json!(first);
    }
    if let Some(last) = part["last"].as_str()
        && all["last"].as_str().is_none_or(|have| last > have)
    {
        all["last"] = json!(last);
        all["to"] = part["to"].clone();
    }
}

/// What a check that found a difference says to do: read that span again, from now by default.
fn reread_lines(name: &str, id: &str, span: &Value) -> Vec<String> {
    let first = span["from"].as_str().unwrap_or("YYYY-MM-DD");
    let last = span["last"].as_str().unwrap_or("YYYY-MM-DD");
    // A series of instants has no next instant to name: the person writes a time after the last one.
    let to = span["to"].as_str().unwrap_or("YYYY-MM-DDTHH:MM:SSZ");
    let hint = if span["to"].is_string() {
        String::new()
    } else {
        format!("。--period-to は、{last} より後の時刻に替えます")
    };
    vec![
        format!("  違う・無い期間: {first} から {last} の間{hint}"),
        format!(
            "  読み直す: quantsdig provider data {name} {id} --yes --from-now --period-from {first} --period-to {to}"
        ),
        "  --from-now を付けると、読み直した値は今から読まれ、過去の時点の答えは変わりません。付けない読み直しは、その期間の過去の時点の答えが変わります"
            .to_owned(),
    ]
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
    fn an_intake_says_how_far_back_it_asked_and_how_to_compare_when_it_added_nothing() {
        let from = json!({"from": "2026-03-04", "to": null, "from_cursor": false});
        let said = fetch_lines("p", "d", &from, 0, false, false);
        assert_eq!(
            said[0],
            "  確かめた範囲: 2026-03-04 以降だけです(それより前の期間は、この取り込みでは聞いていません)"
        );
        assert!(
            said[1].ends_with(':') && said[1].contains("フルパス"),
            "{said:?}"
        );
        assert_eq!(
            said[2],
            "    quantsdig provider data p d --check --yes --period-from YYYY-MM-DD --period-to YYYY-MM-DD"
        );
        assert!(said[3].contains("10万行で約1分"), "{said:?}");
        assert!(
            said.iter()
                .all(|line| !line.contains('<') && !line.contains('>')),
            "nothing a shell reads as a redirection: {said:?}"
        );
        // With rows added: the range alone, in the same words, with no instruction.
        let said = fetch_lines("p", "d", &from, 3, false, false);
        assert_eq!(said.len(), 1, "{said:?}");
        // A source that goes on from a cursor, and a first intake that asks for all.
        let cursor = json!({"from": null, "to": null, "from_cursor": true});
        assert!(fetch_lines("p", "d", &cursor, 0, false, false)[0].contains("前回の続きだけ"));
        let all = json!({"from": null, "to": null, "from_cursor": false});
        assert_eq!(
            fetch_lines("p", "d", &all, 0, false, false),
            vec!["  確かめた範囲: 提供元の返す全範囲です"]
        );
    }

    #[test]
    fn a_period_read_by_hand_says_what_it_asked_and_that_past_answers_change_unless_from_now() {
        let asked = json!({"from": "2026-03-02", "to": "2026-03-05", "from_cursor": false});
        let plain = fetch_lines("p", "d", &asked, 2, true, false);
        assert_eq!(plain[0], "  聞いた範囲: 2026-03-02 から 2026-03-05");
        assert!(
            plain[1].contains("過去の時点の答えが変わります") && plain[1].contains("--from-now"),
            "{plain:?}"
        );
        let now = fetch_lines("p", "d", &asked, 2, true, true);
        assert_eq!(now.len(), 1, "{now:?}");
        assert_eq!(
            fetch_lines("p", "d", &asked, 0, true, false).len(),
            1,
            "no row, no change to say"
        );
    }

    #[test]
    fn the_span_of_a_check_read_in_several_calls_covers_every_call() {
        let part = |from: &str, last: &str, to: &str| json!({"from": from, "last": last, "to": to});
        let (a, b, c) = (
            part("2026-03-05", "2026-03-06", "2026-03-07"),
            Value::Null,
            part("2026-03-02", "2026-03-03", "2026-03-04"),
        );
        // In any order, and with a call that found nothing between: the first of the firsts, the last of the lasts.
        for order in [[&a, &b, &c], [&c, &b, &a], [&b, &a, &c]] {
            let mut all = Value::Null;
            for one in order {
                merge_span(&mut all, one);
            }
            assert_eq!(all, part("2026-03-02", "2026-03-06", "2026-03-07"));
        }
        // Differences in the first call only: the span is that call's.
        let mut all = Value::Null;
        for one in [&c, &Value::Null] {
            merge_span(&mut all, one);
        }
        assert_eq!(all, c);
    }

    #[test]
    fn a_check_that_found_a_difference_gives_the_read_again_with_from_now_first() {
        let span = json!({"from": "2026-03-02", "to": "2026-03-03", "last": "2026-03-02"});
        let said = reread_lines("p", "d", &span);
        assert_eq!(said[0], "  違う・無い期間: 2026-03-02 から 2026-03-02 の間");
        assert_eq!(
            said[1],
            "  読み直す: quantsdig provider data p d --yes --from-now --period-from 2026-03-02 --period-to 2026-03-03"
        );
        assert!(
            said[2].contains("付けない読み直しは、その期間の過去の時点の答えが変わります"),
            "{said:?}"
        );
        // A series of instants has no next instant to name.
        let time =
            json!({"from": "2026-03-02T00:00:00Z", "to": null, "last": "2026-03-02T01:00:00Z"});
        let said = reread_lines("p", "d", &time);
        assert!(
            said[0].contains("2026-03-02T01:00:00Z より後の時刻に替えます"),
            "{said:?}"
        );
        assert!(
            said[1].ends_with("--period-to YYYY-MM-DDTHH:MM:SSZ"),
            "{said:?}"
        );
        assert!(
            said.iter()
                .all(|line| !line.contains('<') && !line.contains('>')),
            "{said:?}"
        );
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
