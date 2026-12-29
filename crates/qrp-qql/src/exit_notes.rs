//! What `exit_return` says of an exit's branches it can never take (qql.md `exit_return`,
//! known-limits R57): a condition on the stage that no position it follows can meet is refused
//! (the query, as the Strategy with stages is), the others are told in the answer's
//! `exit_notes`, which change no value and stop no query.

use qrp_strategy::{DeadBranch, DeadKind, DeadRole, ExitRule};
use serde_json::{Value, json};

use crate::QqlError;

/// The refusal of a branch that no stage can meet, if the exit has one.
///
/// `strategy` is whether the exit's texts are a saved Strategy's (named by `exits.<name>.strategy`)
/// and not written in the query.
pub(crate) fn refusal(
    name: &str,
    strategy: bool,
    rule: &ExitRule,
    horizon: usize,
    lots: u64,
) -> Option<QqlError> {
    let branch = rule
        .dead_branches(horizon, lots)
        .into_iter()
        .find(|b| b.kind == DeadKind::Stage)?;
    let place = if strategy {
        format!("exits.{name}.strategy")
    } else {
        format!("exits.{name}")
    };
    let role = match &branch.role {
        DeadRole::Exit1 => "exit1".to_owned(),
        DeadRole::ExitHeld => "exit_held".to_owned(),
        DeadRole::Track(track) => format!("track {track}"),
    };
    let why = match &branch.role {
        DeadRole::Exit1 => "exit1 が判定されるのは、まだ何も売っていない position.stage が 0 の時だけで、exit1 を売った後（position.stage が 1）には判定しないためです。売った後に見る条件は exit_held に書けます".to_owned(),
        _ if !rule.has_exit1() => "exit1 を書いていないので position.stage は 0 のままで、1 以上の条件は成り立たないためです。1段目（exit1）を書くか、その条件を外してください".to_owned(),
        _ => "exit_return は exit1（1段目）までしか売らず、position.stage は 0（exit1 を売る前）か 1（売った後）にしかならないため、2段目以降の条件は効きません。段のある出口の成績は Preview（portfolio・instruments の strategy）で見てください。1段目の後を見る条件は position.stage == 1 か position.stage >= 1 と書けます".to_owned(),
    };
    let rest = if strategy {
        "この Strategy のまま exit_return には渡せません（保存した版は変わりません。Preview・運用では今までどおり動きます）"
    } else {
        "断らずに追うと、その枝が無いまま値が出てしまいます"
    };
    Some(QqlError::new(
        "QQL_INVALID_QUERY",
        format!(
            "{place} の {role}: `{}` は成り立ちません。{why}（{rest}）",
            branch.text
        ),
    ))
}

/// The notes of an exit: the branches that only a split or a consolidation (lots), the horizon
/// (bars_held) or the single fill (prices) keep from being taken, and an exit1 that sells
/// nothing. Values are not changed by any of them.
pub(crate) fn notes(name: &str, rule: &ExitRule, horizon: usize, lots: u64) -> Vec<Value> {
    let mut notes = Vec::new();
    if rule.exit1_never_sells(lots) {
        notes.push(note(
            name,
            "exit1_lots",
            "exit1",
            None,
            format!(
                "exit1 は売りません。lots {lots} の半分は {} 単元で、1単元に満たないためです（株式の分割・併合で単元数が増えれば売ります）。売りは exit_held・horizon だけで決まります",
                lots / 2
            ),
        ));
    }
    for branch in rule.dead_branches(horizon, lots) {
        if branch.kind == DeadKind::Stage {
            continue;
        }
        let role = match &branch.role {
            DeadRole::Exit1 => "exit1".to_owned(),
            DeadRole::ExitHeld => "exit_held".to_owned(),
            DeadRole::Track(track) => format!("track {track}"),
        };
        let message = match branch.kind {
            DeadKind::BarsHeld => format!(
                "`{}` は成り立ちません。horizon {horizon} では、売りを判定する日の position.bars_held は 0 から {} までで、この条件が真になる日がないためです。その枝では売れません（値は、この条件を書かない時と同じです）",
                branch.text,
                horizon.saturating_sub(2)
            ),
            DeadKind::Lots => format!(
                "`{}` は、lots {lots} の保有では成り立ちません（exit1 を売った後の保有は {} 単元）。株式の分割・併合で単元数が変われば成り立つことがあります。成り立たない間、その枝では売れません（値は、この条件を書かない時と同じです）",
                branch.text,
                lots - lots / 2
            ),
            DeadKind::EntryPrices => format!(
                "`{}` は成り立ちません。exit_return は買い増さないので、position.entry_price と position.first_entry_price は同じ値です（Preview は既定で買い増すので、違うことがあります）。その枝では売れません（値は、この条件を書かない時と同じです）",
                branch.text
            ),
            DeadKind::Stage => unreachable!("refused"),
        };
        let kind = match branch.kind {
            DeadKind::BarsHeld => "bars_held",
            DeadKind::Lots => "lots",
            _ => "entry_prices",
        };
        notes.push(note(name, kind, &role, Some(&branch), message));
    }
    notes
}

fn note(name: &str, kind: &str, role: &str, branch: Option<&DeadBranch>, message: String) -> Value {
    let mut note = json!({"exit": name, "kind": kind, "role": role, "message": message});
    if let Some(branch) = branch {
        note["condition"] = json!(branch.text);
    }
    note
}

/// The note of the positions whose snapshot was not known on the decision day: where a
/// condition reads it, it holds for none of them (a `|` branch beside it still sells).
pub(crate) fn unknown_snapshot(name: &str, snapshot: &str, positions: u64, unknown: u64) -> Value {
    json!({
        "exit": name,
        "kind": "snapshot_unknown",
        "snapshot": snapshot,
        "positions": positions,
        "unknown": unknown,
        "message": format!(
            "{positions} 件の保有のうち {unknown} 件は、判断の日に position.snap.{snapshot} が分かりませんでした。その保有では、position.snap.{snapshot} を読む条件は成り立ちません（`|` で並べた別の条件では売れます）"
        ),
    })
}

/// The note of the positions an `exit_return` leaves without a value because a delisting
/// notice touches them: the Strategy would not have bought the instrument, or would have sold
/// it, on a decision day before the exit's own sale (strategy.md 4.3a, quantity-engine.md
/// 4.6a). The exit never reads a notice; only the answer does, and these are left out of every
/// sum, mean and count of the measure.
pub(crate) fn delisting_rows(name: &str, positions: u64, left_out: u64) -> Value {
    json!({
        "exit": name,
        "kind": "delisting_notice",
        "positions": positions,
        "left_out": left_out,
        "message": format!(
            "{positions} 件の保有のうち {left_out} 件は、保有の期間に上場廃止の通知が使えるようになった日があり、Strategy の試算ならその銘柄を買わないか、出口の売りより前に売ります。exit_return はその行を値なし（exit_state は 6）にし、平均・件数・勝率などの集計から外しました。出口は通知を読みません（判断には混ぜず、答えだけで外しています）"
        ),
    })
}

/// The notes of what an exit's follow left without a value for a reason of the Strategy's
/// rules (`counts` by [`crate::exit::LEFT_CODES`]): the rows are out of the aggregates, each
/// with its `exit_state`. `bought` is the positions bought.
pub(crate) fn left_rows(name: &str, bought: u64, counts: &[u64]) -> Vec<Value> {
    let mut notes = Vec::new();
    let [delisting, supervised, exit_true, exit_unknown, closed] = counts else {
        return notes;
    };
    if *delisting > 0 {
        notes.push(delisting_rows(name, bought, *delisting));
    }
    let rows = |kind: &str, n: u64, state: u32, message: String| json!({"exit": name, "kind": kind, "rows": n, "exit_state": state, "message": message});
    if *supervised > 0 {
        notes.push(rows("supervised", *supervised, 7, format!(
            "{supervised} 行は、判断の日にその銘柄が監理銘柄でした（使える通知で決めます）。Strategy の試算は監理銘柄を買わないので、exit_return はその行を値なし（exit_state は 7）にし、平均・件数・勝率などの集計から外しました。出口は通知を読みません（判断には混ぜず、答えだけで外しています）"
        )));
    }
    if *exit_true > 0 {
        notes.push(rows("exit_at_decision", *exit_true, 8, format!(
            "{exit_true} 行は、判断の日に出口（市場の出口）が成立していました。Strategy の試算は、出口が成立する日には買いません。exit_return はその行を値なし（exit_state は 8）にし、平均・件数・勝率などの集計から外しました（それまでは買ったことにして値を出していました）"
        )));
    }
    if *exit_unknown > 0 {
        notes.push(rows("exit_unknown_at_decision", *exit_unknown, 9, format!(
            "{exit_unknown} 行は、判断の日に出口（市場の出口）を算出できませんでした（0除算など）。Strategy の試算は、出口を算出できない日には買いません。exit_return はその行を値なし（exit_state は 9）にし、集計から外しました（それまでは買ったことにして値を出していました）"
        )));
    }
    if *closed > 0 {
        notes.push(rows("closed_by_conversion", *closed, 10, format!(
            "{closed} 件の保有は、分割・併合の換算で1株未満になり、エンジンと同じくその保有を手放した扱い（売りなし）にしました。exit_return はその行を値なし（exit_state は 10）にし、集計から外しました（それまでは0株のまま売ったことにして値を出していました）"
        )));
    }
    notes
}
