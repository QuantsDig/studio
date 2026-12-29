//! `GET /api/rules`: the ledger of known approximations (K) and conventions (R) that the
//! screen's 「前提とルール」 page shows (docs/spec/known-limits.md).
//!
//! The Markdown file is the one source (案B): it is compiled into the binary and read here
//! strictly, so the page and the document can not differ and the screen copies no text. A row
//! that does not follow the format fails the read with its line number (and the test on the
//! real file with it), instead of being shown half-read. Sentences are returned as written;
//! only the fixed fields of a row are split (status, scope, warnings).

use std::sync::OnceLock;

use serde::Serialize;
use serde_json::json;

use crate::http::Response;

/// The ledger as compiled into this build.
const SOURCE: &str = include_str!("../../../docs/spec/known-limits.md");

const STATUSES: [&str; 6] = ["未対応", "対応中", "対応済み", "受け入れ", "未確認", "現行"];
const SCOPES: [&str; 6] = ["Backtest", "Paper", "Live", "QQL", "データ", "全体"];
const LABELS: [&str; 3] = ["【事実】", "【推測】", "【未確認】"];

#[derive(Debug, PartialEq, Serialize)]
pub struct Rules {
    pub title: String,
    /// The text above the first rule: what the kinds, ids, states and labels mean.
    pub intro: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    /// `approximation` (K) or `convention` (R).
    pub kind: &'static str,
    pub title: String,
    /// The state word (未対応・対応中・対応済み・受け入れ・未確認・現行).
    pub status: String,
    /// Who decided and when, and the rest of the state sentence (the parentheses' content).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_note: Option<String>,
    pub scope: Vec<String>,
    /// The sentence in parentheses after the scope list, if any (an exception to the scope).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_note: Option<String>,
    pub engine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measurement: Option<String>,
    pub sources: String,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Warning {
    /// The name in a report or a reason code; null for a planned warning without a name yet.
    pub name: Option<String>,
    pub note: Option<String>,
    /// Not in the code yet: the screen does not link it.
    pub planned: bool,
}

/// The ledger of this build, or the reason it can not be read.
pub fn rules() -> &'static Result<Rules, String> {
    static RULES: OnceLock<Result<Rules, String>> = OnceLock::new();
    RULES.get_or_init(|| parse(SOURCE))
}

/// Whether this build's ledger can be read. The Service calls it once as it starts and
/// stops when it can not, so a mistake in the document surfaces at start (not at the first
/// request of the page).
pub fn check() -> Result<(), String> {
    rules().as_ref().map(|_| ()).map_err(String::clone)
}

/// `GET /api/rules`: `{"version", "title", "intro", "rows": [...]}`. `version` is the build
/// that carries the document (the ledger is compiled in).
pub fn respond(build_id: &str) -> Response {
    match rules() {
        Ok(rules) => {
            let mut value = json!({"version": build_id});
            value["title"] = json!(rules.title);
            value["intro"] = json!(rules.intro);
            value["rows"] = json!(rules.rows);
            Response::json(200, &value)
        }
        Err(reason) => {
            eprintln!("qrp service: rules: {reason}");
            Response::error(500, "INTERNAL", "the Service failed; see logs/service.log")
        }
    }
}

struct Open {
    line: usize,
    id: String,
    kind: &'static str,
    title: String,
    head: Option<Head>,
    fields: Vec<(String, String)>,
}

struct Head {
    status: String,
    status_note: Option<String>,
    scope: Vec<String>,
    scope_note: Option<String>,
}

/// Reads the document. Errors name the line (`known-limits.md:<line>: …`).
pub fn parse(text: &str) -> Result<Rules, String> {
    let lines: Vec<&str> = text.lines().collect();
    let at = |n: usize, why: &str| format!("known-limits.md:{}: {why}", n + 1);
    let title = lines
        .first()
        .and_then(|line| line.strip_prefix("# "))
        .ok_or_else(|| at(0, "the first line must be the title `# …`"))?
        .trim()
        .to_owned();
    let rule = lines
        .iter()
        .position(|line| line.trim() == "---")
        .ok_or_else(|| at(0, "no `---` after the introduction"))?;
    let intro = lines[1..rule].join("\n").trim().to_owned();

    let mut rows: Vec<Row> = Vec::new();
    let mut open: Option<Open> = None;
    let mut section: Option<&'static str> = None;
    let mut next = [1usize, 1usize]; // the next number of K and of R
    for (n, line) in lines.iter().enumerate().skip(rule + 1) {
        let line = line.trim_end();
        if line == "---" || line.starts_with("## ") {
            if let Some(row) = open.take() {
                rows.push(finish(row)?);
            }
            if let Some(name) = line.strip_prefix("## ") {
                section = Some(match name.trim() {
                    "近似" => "近似",
                    "規約" => "規約",
                    other => return Err(at(n, &format!("unknown section `## {other}`"))),
                });
            }
            continue;
        }
        if let Some(heading) = line.strip_prefix("### ") {
            if let Some(row) = open.take() {
                rows.push(finish(row)?);
            }
            let (id, row_title) = heading
                .split_once(' ')
                .filter(|(_, rest)| !rest.trim().is_empty())
                .ok_or_else(|| at(n, "a rule heading is `### <ID> <title>`"))?;
            let (kind, slot) = match (id.chars().next(), section) {
                (Some('K'), Some("近似")) => ("approximation", 0),
                (Some('R'), Some("規約")) => ("convention", 1),
                _ => {
                    return Err(at(
                        n,
                        &format!("`{id}` is not under its section (K under 近似, R under 規約)"),
                    ));
                }
            };
            let number: usize = id[1..]
                .parse()
                .map_err(|_| at(n, &format!("`{id}` is not K<number> or R<number>")))?;
            if number != next[slot] {
                return Err(at(
                    n,
                    &format!(
                        "`{id}` breaks the numbering (expected {}{}; ids are never removed or renumbered)",
                        &id[..1],
                        next[slot]
                    ),
                ));
            }
            next[slot] += 1;
            open = Some(Open {
                line: n,
                id: id.to_owned(),
                kind,
                title: row_title.trim().to_owned(),
                head: None,
                fields: Vec::new(),
            });
            continue;
        }
        let Some(row) = open.as_mut() else {
            continue; // prose between rules
        };
        if line.is_empty() {
            continue;
        }
        let bullet = line
            .strip_prefix("- ")
            .ok_or_else(|| at(n, "a rule is written as `- <item>: <sentence>` lines"))?;
        if row.head.is_none() {
            row.head = Some(read_head(bullet, row, n)?);
            continue;
        }
        let (key, value) = bullet
            .split_once(": ")
            .or_else(|| bullet.strip_suffix(':').map(|key| (key, "")))
            .ok_or_else(|| at(n, "an item is `- <item>: <sentence>`"))?;
        let key = FIELDS
            .iter()
            .find(|field| **field == key)
            .ok_or_else(|| at(n, &format!("unknown item `{key}`")))?;
        if row.fields.iter().any(|(k, _)| k == key) {
            return Err(at(n, &format!("the item `{key}` is written twice")));
        }
        if value.trim().is_empty() {
            return Err(at(n, &format!("the item `{key}` is empty")));
        }
        row.fields
            .push(((*key).to_owned(), value.trim().to_owned()));
    }
    if let Some(row) = open.take() {
        rows.push(finish(row)?);
    }
    if rows.is_empty() {
        return Err(at(rule, "no rules"));
    }
    Ok(Rules { title, intro, rows })
}

const FIELDS: [&str; 6] = [
    "エンジンの扱い",
    "現実",
    "偏りの向き",
    "測定",
    "出典",
    "参照する警告",
];

/// `種別: 近似／状態: 現行（…）／対象: Backtest・Paper`
fn read_head(bullet: &str, row: &Open, n: usize) -> Result<Head, String> {
    let at = |why: &str| format!("known-limits.md:{}: {why}", n + 1);
    let rest = bullet
        .strip_prefix("種別: ")
        .ok_or_else(|| at("the first item is `種別: …／状態: …／対象: …`"))?;
    let (kind, rest) = rest
        .split_once("／状態: ")
        .ok_or_else(|| at("`／状態: ` follows the 種別"))?;
    let expected = if row.kind == "approximation" {
        "近似"
    } else {
        "規約"
    };
    if kind.trim() != expected {
        return Err(at(&format!(
            "`{}` is {expected}, not `{}`",
            row.id,
            kind.trim()
        )));
    }
    let (status, scope) = rest
        .split_once("／対象: ")
        .ok_or_else(|| at("`／対象: ` follows the 状態"))?;
    let (status, status_note) = read_status(status.trim()).map_err(|why| at(&why))?;
    // `Backtest・Paper（QQLの `instruments` を除く。K4）`: the （） after the list is a note.
    let scope = scope.trim();
    let (list, scope_note) = match scope.split_once('（') {
        Some((list, inner)) => {
            let (inside, tail) = balanced(inner).ok_or_else(|| at("unbalanced （） in 対象"))?;
            if !tail.trim().is_empty() {
                return Err(at("nothing follows the （） after the 対象 list"));
            }
            (list.trim(), Some(inside.trim().to_owned()))
        }
        None => (scope, None),
    };
    let mut scopes = Vec::new();
    for part in list.split('・') {
        if !SCOPES.contains(&part) {
            return Err(at(&format!(
                "`{part}` is not a scope ({})",
                SCOPES.join("・")
            )));
        }
        if scopes.iter().any(|seen| seen == part) {
            return Err(at(&format!("the scope `{part}` is written twice")));
        }
        scopes.push(part.to_owned());
    }
    Ok(Head {
        status,
        status_note,
        scope: scopes,
        scope_note,
    })
}

/// `現行（決定の記録なし）。全銘柄で…` → (`現行`, `決定の記録なし。全銘柄で…`).
fn read_status(text: &str) -> Result<(String, Option<String>), String> {
    let word = STATUSES
        .iter()
        .find(|word| text.starts_with(**word))
        .ok_or_else(|| format!("the state starts with one of {}", STATUSES.join("・")))?;
    let rest = text[word.len()..].trim();
    let note = if rest.is_empty() {
        None
    } else {
        let inner = rest
            .strip_prefix('（')
            .ok_or_else(|| "after the state word comes `（…）` or nothing".to_owned())?;
        let (inside, tail) = balanced(inner).ok_or_else(|| "unbalanced （）".to_owned())?;
        let tail = tail.trim().trim_start_matches('。').trim();
        let inside = inside.trim();
        Some(if tail.is_empty() {
            inside.to_owned()
        } else if inside.ends_with('。') {
            format!("{inside}{tail}")
        } else {
            format!("{inside}。{tail}")
        })
    };
    if matches!(*word, "受け入れ" | "対応中") && note.is_none() {
        return Err(format!(
            "`{word}` needs who and when in （）, e.g. 受け入れ（ユーザー決定 2026-11-10）"
        ));
    }
    Ok(((*word).to_owned(), note))
}

/// The text up to the `）` that closes an already opened `（`, and what follows it.
fn balanced(text: &str) -> Option<(&str, &str)> {
    let mut depth = 1usize;
    for (at, c) in text.char_indices() {
        match c {
            '（' => depth += 1,
            '）' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&text[..at], &text[at + '）'.len_utf8()..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn finish(open: Open) -> Result<Row, String> {
    let at = |why: &str| format!("known-limits.md:{}: {}: {why}", open.line + 1, open.id);
    let head = open
        .head
        .ok_or_else(|| at("no `種別: …／状態: …／対象: …` item"))?;
    let take = |key: &str| {
        open.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    let approximation = open.kind == "approximation";
    let need = |key: &str| take(key).ok_or_else(|| at(&format!("the item `{key}` is missing")));
    let need_if_approximation = |key: &str| {
        if approximation {
            need(key).map(Some)
        } else {
            Ok(take(key))
        }
    };
    let direction = need_if_approximation("偏りの向き")?;
    let measurement = need_if_approximation("測定")?;
    let reality = need_if_approximation("現実")?;
    for (key, value) in [("偏りの向き", &direction), ("測定", &measurement)] {
        let Some(value) = value else { continue };
        if !LABELS.iter().any(|label| value.starts_with(label)) {
            return Err(at(&format!(
                "`{key}` starts with a label ({})",
                LABELS.join("")
            )));
        }
    }
    if let Some(value) = &measurement
        && value.contains("【事実】")
        && !has_date(value)
    {
        return Err(at("a 【事実】 measurement carries its date (YYYY-MM-DD)"));
    }
    let warnings = parse_warnings(&need("参照する警告")?).map_err(|why| at(&why))?;
    Ok(Row {
        kind: open.kind,
        title: open.title,
        status: head.status,
        status_note: head.status_note,
        scope: head.scope,
        scope_note: head.scope_note,
        engine: need("エンジンの扱い")?,
        reality,
        direction,
        measurement,
        sources: need("出典")?,
        warnings,
        id: open.id,
    })
}

/// A `YYYY-MM-DD` anywhere in the text.
fn has_date(text: &str) -> bool {
    text.as_bytes().windows(10).any(|w| {
        w.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
    })
}

/// `` `a`（note）／（予定）`b`（note）／（予定）説明 `` or `なし。`.
fn parse_warnings(text: &str) -> Result<Vec<Warning>, String> {
    let text = text.trim();
    let text = text.strip_suffix('。').unwrap_or(text);
    if text == "なし" {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in split_top_level(text) {
        let entry = entry.trim();
        let (planned, entry) = match entry.strip_prefix("（予定）") {
            Some(rest) => (true, rest.trim()),
            None => (false, entry),
        };
        if let Some(rest) = entry.strip_prefix('`') {
            let (name, after) = rest
                .split_once('`')
                .filter(|(name, _)| !name.is_empty())
                .ok_or_else(|| format!("a warning name is closed by a backtick: `{entry}`"))?;
            let after = after.trim();
            let note = if after.is_empty() {
                None
            } else {
                let inner = after
                    .strip_prefix('（')
                    .ok_or_else(|| format!("after `{name}` comes `（note）` or nothing"))?;
                let (inside, tail) =
                    balanced(inner).ok_or_else(|| format!("unbalanced （） after `{name}`"))?;
                if !tail.trim().is_empty() {
                    return Err(format!(
                        "after `{name}（…）` separate the next warning with `／`: {tail}"
                    ));
                }
                Some(inside.trim().to_owned())
            };
            out.push(Warning {
                name: Some(name.to_owned()),
                note,
                planned,
            });
        } else if planned && !entry.is_empty() {
            out.push(Warning {
                name: None,
                note: Some(entry.to_owned()),
                planned,
            });
        } else {
            return Err(format!(
                "a warning is `名前` (backticks), `（予定）…`, or なし: `{entry}`"
            ));
        }
    }
    Ok(out)
}

/// Splits at `／` that is outside （）.
fn split_top_level(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut from = 0;
    for (at, c) in text.char_indices() {
        match c {
            '（' => depth += 1,
            '）' => depth = depth.saturating_sub(1),
            '／' if depth == 0 => {
                parts.push(&text[from..at]);
                from = at + '／'.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[from..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn real() -> &'static Rules {
        match rules() {
            Ok(rules) => rules,
            Err(reason) => panic!("{reason}"),
        }
    }

    const ONE: &str = "# T\n\nintro\n\n---\n\n## 近似\n\n### K1 題\n- 種別: 近似／状態: 現行（決定の記録なし）／対象: Backtest・Paper\n- エンジンの扱い: e\n- 現実: r\n- 偏りの向き: 【推測】d\n- 測定: 【事実】m（2026-11-10）\n- 出典: s\n- 参照する警告: なし。\n";

    #[test]
    fn a_row_is_read_with_its_fixed_fields_split() {
        let rules = parse(ONE).unwrap();
        assert_eq!((rules.title.as_str(), rules.intro.as_str()), ("T", "intro"));
        let row = &rules.rows[0];
        assert_eq!((row.id.as_str(), row.kind), ("K1", "approximation"));
        assert_eq!(row.status, "現行");
        assert_eq!(row.status_note.as_deref(), Some("決定の記録なし"));
        assert_eq!(row.scope, ["Backtest", "Paper"]);
        assert_eq!(row.direction.as_deref(), Some("【推測】d"));
        assert!(row.warnings.is_empty());
    }

    #[test]
    fn the_state_sentence_is_split_into_a_word_and_the_parenthesised_note() {
        assert_eq!(read_status("未確認").unwrap(), ("未確認".into(), None));
        assert_eq!(
            read_status("未対応（方針待ち）").unwrap(),
            ("未対応".into(), Some("方針待ち".into()))
        );
        // Text after the parentheses is part of the note; a second （） stays as written.
        assert_eq!(
            read_status(
                "受け入れ（AGENTS.md §5 の不変条件）。18:00 JSTの値は現行（決定の記録なし）"
            )
            .unwrap(),
            (
                "受け入れ".into(),
                Some("AGENTS.md §5 の不変条件。18:00 JSTの値は現行（決定の記録なし）".into())
            )
        );
        // Nested （） inside the first group.
        assert_eq!(
            read_status("対応中（a（b）c）").unwrap().1.as_deref(),
            Some("a（b）c")
        );
        assert!(read_status("受け入れ").is_err(), "who and when are needed");
        assert!(read_status("対応中").is_err());
        assert!(read_status("保留（x）").is_err());
        assert!(read_status("現行 x").is_err());
    }

    #[test]
    fn warnings_are_names_planned_names_or_planned_descriptions() {
        let got = parse_warnings(
            "`a`（判断の内訳。実在）／（予定）`b`（note）／（予定）専用の警告（名前は未決）／`c`。",
        )
        .unwrap();
        assert_eq!(
            got,
            vec![
                Warning {
                    name: Some("a".into()),
                    note: Some("判断の内訳。実在".into()),
                    planned: false
                },
                Warning {
                    name: Some("b".into()),
                    note: Some("note".into()),
                    planned: true
                },
                Warning {
                    name: None,
                    note: Some("専用の警告（名前は未決）".into()),
                    planned: true
                },
                Warning {
                    name: Some("c".into()),
                    note: None,
                    planned: false
                },
            ]
        );
        assert!(parse_warnings("なし。").unwrap().is_empty());
        assert!(parse_warnings("なし").unwrap().is_empty());
        // Names joined by `・`, an unplanned description and a missing note bracket are refused.
        assert!(parse_warnings("`a`・`b`（x）").is_err());
        assert!(parse_warnings("説明だけ").is_err());
        assert!(parse_warnings("`a`（x）`b`").is_err());
        assert!(parse_warnings("`a").is_err());
        assert!(parse_warnings("`a`（x").is_err());
    }

    /// Each way of leaving the format names the line, so the PR that edits the ledger sees what
    /// to fix.
    #[test]
    fn a_row_that_leaves_the_format_fails_with_its_line() {
        let replace = |from: &str, to: &str| ONE.replace(from, to);
        let cases = [
            (replace("- 現実: r\n", ""), "現実"),
            (replace("- 出典: s\n", ""), "出典"),
            (replace("- 参照する警告: なし。\n", ""), "参照する警告"),
            (replace("【推測】d", "d"), "label"),
            (replace("【事実】m（2026-11-10）", "【事実】m"), "date"),
            (replace("- 現実: r\n", "- 現実: r\n- 現実: r2\n"), "twice"),
            (
                replace("- 出典: s\n", "- 出典: s\n- 備考: x\n"),
                "unknown item",
            ),
            (
                replace("／対象: Backtest・Paper", "／対象: Backtest・Foo"),
                "scope",
            ),
            (
                replace("／対象: Backtest・Paper", "／対象: Paper・Paper"),
                "twice",
            ),
            (replace("種別: 近似", "種別: 規約"), "近似"),
            (replace("### K1 題", "### K2 題"), "numbering"),
            (replace("### K1 題", "### R1 題"), "section"),
            (replace("### K1 題", "### K1"), "heading"),
            (
                replace("- エンジンの扱い: e\n", "- エンジンの扱い: \n"),
                "empty",
            ),
            (
                replace("- エンジンの扱い: e\n", "エンジンの扱い: e\n"),
                "- <item>",
            ),
            (replace("現行（決定の記録なし）", "保留（x）"), "state"),
            (replace("\n---\n", "\n"), "---"),
        ];
        for (text, needle) in cases {
            let error = parse(&text).expect_err(needle);
            assert!(error.starts_with("known-limits.md:"), "{error}");
            assert!(error.contains(needle), "{needle}: {error}");
        }
    }

    #[test]
    fn a_convention_may_leave_out_reality_direction_and_measurement() {
        let text = "# T\n\n---\n\n## 規約\n\n### R1 題\n- 種別: 規約／状態: 現行（決定の記録なし）／対象: 全体\n- エンジンの扱い: e\n- 出典: s\n- 参照する警告: なし。\n";
        let rules = parse(text).unwrap();
        let row = &rules.rows[0];
        assert_eq!((row.kind, row.reality.as_ref()), ("convention", None));
        // The keys are left out of the JSON, not null.
        let value = serde_json::to_value(row).unwrap();
        assert!(value.get("direction").is_none() && value.get("status_note").is_some());
    }

    #[test]
    fn the_response_carries_the_rows_in_the_screens_shape() {
        let response = respond("b1");
        assert_eq!(response.status, 200);
        let value: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(value["version"], "b1");
        assert!(value["intro"].as_str().unwrap().contains("近似"));
        let rows = value["rows"].as_array().unwrap();
        assert_eq!(rows.len(), real().rows.len());
        let k1 = &rows[0];
        assert_eq!(k1["id"], "K1");
        assert_eq!(k1["kind"], "approximation");
        assert_eq!(k1["status"], "対応済み");
        assert!(k1["status_note"].as_str().unwrap().contains("ユーザー決定"));
        assert!(k1["warnings"][0]["name"] == "limit_day_unfilled");
        assert_eq!(k1["warnings"][0]["planned"], false);
    }

    /// The ids are K1..Kn and R1..Rm with no gap: a row is never removed or renumbered (an
    /// outside link and a warning point to it). The least counts are the ledger when it was
    /// first merged; a row that is added raises what is written here only if it wants to.
    #[test]
    fn the_real_ledger_keeps_every_id() {
        let ids: Vec<&str> = real().rows.iter().map(|row| row.id.as_str()).collect();
        let count = |prefix: char| ids.iter().filter(|id| id.starts_with(prefix)).count();
        assert!(count('K') >= 16, "K rows: {}", count('K'));
        assert!(count('R') >= 24, "R rows: {}", count('R'));
        let unique: BTreeSet<&&str> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    /// 偏りの向き and 測定 state what moves and by how much; they do not judge (the ledger's
    /// own rule: no 良い・悪い・危険・楽観・悲観).
    #[test]
    fn the_real_ledger_has_no_judging_words_in_a_direction_or_a_measurement() {
        for row in &real().rows {
            for text in [&row.direction, &row.measurement].into_iter().flatten() {
                for word in ["良い", "悪い", "危険", "楽観", "悲観"] {
                    assert!(!text.contains(word), "{}: `{word}` in `{text}`", row.id);
                }
            }
        }
    }

    /// Every `*.md` a source names (outside the shared folder) is a file of the repository.
    #[test]
    fn the_real_ledger_names_documents_that_exist() {
        let root = repo();
        for row in &real().rows {
            let mut text = row.sources.clone();
            // `/mnt/project-files/…/x.md` is outside the repository; drop those paths.
            while let Some(at) = text.find("/mnt/project-files/") {
                let end = text[at..]
                    .find(|c: char| {
                        !(c.is_ascii_alphanumeric()
                            || "/._-".contains(c)
                            || (!c.is_ascii() && c != '、' && c != '）' && c != '。'))
                    })
                    .map_or(text.len(), |n| at + n);
                text.replace_range(at..end, "");
            }
            for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || "._-".contains(c))) {
                let Some(name) = word.strip_suffix(".md").filter(|n| !n.is_empty()) else {
                    continue;
                };
                let file = format!("{name}.md");
                let found =
                    root.join(&file).exists() || root.join("docs/spec").join(&file).exists();
                assert!(
                    found,
                    "{}: `{file}` is not in docs/spec or the root",
                    row.id
                );
            }
        }
    }

    fn sources(dir: &Path, out: &mut String) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("src/rules.rs")
            {
                // This file lists the names, so it does not count as the code that has them.
                out.push_str(&fs::read_to_string(&path).unwrap());
                out.push('\n');
            }
        }
    }

    fn mentions(code: &str, name: &str) -> bool {
        code.match_indices(name).any(|(at, _)| {
            let before = code[..at].chars().next_back();
            let after = code[at + name.len()..].chars().next();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            !word(before) && !word(after)
        })
    }

    /// A warning without （予定） is a name the code has (a report item, a reason code), and a
    /// （予定） name is one it does not have yet: the ledger can neither point at a name that was
    /// renamed away, nor stay `planned` after the name came in.
    #[test]
    fn warning_names_match_the_code() {
        let mut code = String::new();
        for krate in fs::read_dir(repo().join("crates")).unwrap().flatten() {
            sources(&krate.path(), &mut code);
        }
        for row in &real().rows {
            for warning in &row.warnings {
                let Some(name) = &warning.name else { continue };
                let present = mentions(&code, name);
                assert!(
                    present != warning.planned,
                    "{}: `{name}` is {} in the code",
                    row.id,
                    if present { "already" } else { "not" }
                );
            }
        }
    }
}
