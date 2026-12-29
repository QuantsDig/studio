//! What an operation tells the person about its stops (A9-7): the day its advance stopped,
//! the code of the stop and what to check by hand, and the days that went on without BUYs
//! (quantity-engine.md 4.6b). Facts from the operation's own records only: the screen's
//! attention field and the morning report show them as they are, with no verdict.

use serde::Serialize;

use crate::operation::{OperationStore, RunStatus};
use crate::trading::TradingError;

/// The stop of the latest advance, when it did not reach the last day.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct StopNotice {
    /// The observation day whose day loop stopped (`YYYY-MM-DD`), when it was one.
    pub day: Option<String>,
    pub code: String,
    pub message: String,
    /// Whether the stop was in that day's decision.
    pub in_decision: bool,
    /// The last day of the journal.
    pub last_success_day: Option<String>,
    /// When the advance ended (UTC, RFC 3339).
    pub at: String,
    /// One fixed line per code: what to check by hand next.
    pub next_check: &'static str,
}

/// A day that went on without BUYs after a stop of its decision.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct DegradedNotice {
    pub day: String,
    pub code: String,
    pub message: String,
}

/// What one operation has to tell; none when it has nothing.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct OperationNotice {
    pub operation_id: String,
    pub stop: Option<StopNotice>,
    /// Oldest first.
    pub degraded: Vec<DegradedNotice>,
}

/// The line that says what to check by hand for a stop of `code` (fixed text per code).
pub fn next_check(code: &str) -> &'static str {
    match code {
        "ORDER_SHARE_FACTOR_UNAVAILABLE" => {
            "止まった日の保有銘柄に日足の行はあるのに、分割・併合の係数の行がありません。その日の日足の取り込みを確かめてください"
        }
        "ORDER_VALUATION_PRICE_UNAVAILABLE" => {
            "保有銘柄の終値が読めません。その銘柄の日足の行(止まった日と前日)を確かめてください"
        }
        "ORDER_CASH_NEGATIVE" => {
            "約定でその運用の現金がマイナスになりました。止まった日の約定と、現金の記録を確かめてください"
        }
        "ORDER_QUANTITY_NOT_EXACTLY_REPRESENTABLE" | "ORDER_AMOUNT_OUT_OF_RANGE" => {
            "数量または金額が扱える範囲の外です。止まった日の価格と保有数量(分割の係数を含む)を確かめてください"
        }
        "ORDER_HELD_OR_PENDING_INPUT_MISSING" | "ORDER_BUY_NOT_SIZED" => {
            "判断と注文の組み立てが食い違いました。止まった日の保有銘柄の判断の行を確かめてください"
        }
        "PRIMARY_POPULATION_DAY_MISSING" => {
            "止まった日に価格行がありません。その日の日足の取り込みを確かめてください"
        }
        "STRATEGY_NOT_FOUND" => {
            "運用の元のStrategyの版が見つかりません。Strategyの一覧に、その版があるかを確かめてください"
        }
        "OPERATION_STORE_UNAVAILABLE" | "TRADING_STORE_UNAVAILABLE" => {
            "運用の記録を読み書きできません。保存場所の空き容量と権限を確かめてください"
        }
        "ADVANCE_INTERNAL" => {
            "日の処理がプログラムの内部エラーで止まりました。データや運用の設定の誤りではありません。この運用を止めても、ほかの運用と次の日の計算は進みます。止まった日の前後と、Serviceのログの panic の行を添えて報告してください"
        }
        _ => "原因のコードを、前提とルール(/rules)とServiceのログで確かめてください",
    }
}

fn stop_of(status: &RunStatus) -> Option<StopNotice> {
    let stop = status.error.as_ref()?;
    Some(StopNotice {
        day: stop.session.clone(),
        code: stop.code.clone(),
        message: stop.message.clone(),
        in_decision: stop.in_decision,
        last_success_day: status.last_success_day.clone(),
        at: status.at.clone(),
        next_check: next_check(&stop.code),
    })
}

/// What operation `operation_id` has to tell, or none when its latest advance reached the
/// last day and no day went without BUYs.
pub fn operation_notice(
    store: &OperationStore,
    operation_id: &str,
) -> Result<Option<OperationNotice>, TradingError> {
    let stop = store.status(operation_id)?.as_ref().and_then(stop_of);
    let degraded: Vec<DegradedNotice> = store
        .degraded_days(operation_id)?
        .into_iter()
        .map(|d| DegradedNotice {
            day: d.day,
            code: d.code,
            message: d.message,
        })
        .collect();
    if stop.is_none() && degraded.is_empty() {
        return Ok(None);
    }
    Ok(Some(OperationNotice {
        operation_id: operation_id.to_owned(),
        stop,
        degraded,
    }))
}

/// The notices of every operation that has one, by number. A stopped (not deleted) operation
/// is told as well: its last stop is the reason it stopped.
pub fn operation_notices(store: &OperationStore) -> Result<Vec<OperationNotice>, TradingError> {
    let mut out = Vec::new();
    for operation in store.list()? {
        if let Some(notice) = operation_notice(store, &operation.definition.operation_id)? {
            out.push(notice);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_code_has_its_own_line_and_an_unknown_one_points_to_the_rules() {
        let codes = [
            "ORDER_SHARE_FACTOR_UNAVAILABLE",
            "ORDER_VALUATION_PRICE_UNAVAILABLE",
            "ORDER_CASH_NEGATIVE",
            "ORDER_QUANTITY_NOT_EXACTLY_REPRESENTABLE",
            "ORDER_HELD_OR_PENDING_INPUT_MISSING",
            "PRIMARY_POPULATION_DAY_MISSING",
            "STRATEGY_NOT_FOUND",
            "OPERATION_STORE_UNAVAILABLE",
            "ADVANCE_INTERNAL",
        ];
        let other = next_check("SOMETHING_ELSE");
        for code in codes {
            assert_ne!(next_check(code), other, "{code}");
        }
        assert!(other.contains("/rules"));
    }
}
