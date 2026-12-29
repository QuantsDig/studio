//! `fx_trial_pairs` (docs/spec/qql.md §2.11b): the same rules tried on several pairs, one
//! `fx_trial` a pair, and what the trials say together.
//!
//! The trials are run one after another by the caller (the bars of one pair are held at a
//! time); this module names the trial of each pair ([`compile`]) and sets their results side
//! by side ([`combine`]). What is said of the pairs together is only what the trials' own
//! sums give exactly: counts, sums and what follows from them. A median, a drawdown or a
//! losing streak of the pairs together would need one order of every trade, and is not said.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::fx::{minute_asset_of, minute_pair_of};
use crate::fx_trial::FxTrial;

/// The most pairs of one query.
pub const MAX_PAIRS: usize = 16;

/// The keys of an `fx_trial` that shape its list of trades or add tables to it: the pairs'
/// query has no list of trades, so it takes none of them.
const NOT_TAKEN: [&str; 6] = [
    "asset",
    "limit",
    "order",
    "horizons",
    "trade_stats",
    "expected",
];

/// The keys of an `fx_trial` that hold the rules' expressions.
const RULES: [&str; 3] = ["let", "long", "short"];

pub struct FxTrialPairs {
    pub id: String,
    pub canonical: Value,
    /// The trial of each pair, in the order of [`qrp_data::FX_REAL_PAIRS`].
    pub trials: Vec<FxTrial>,
}

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// What [`written`] reads: the pairs, and each asset's own hours when any are written.
pub(crate) type Written = (Vec<&'static str>, Option<Map<String, Value>>);

/// The pairs of `assets` (in the order of [`qrp_data::FX_REAL_PAIRS`], whatever order is written)
/// and the hours of `hours_by_asset`, by asset.
pub(crate) fn written(object: &Map<String, Value>) -> Result<Written, QqlError> {
    let shape = || {
        invalid(
            "assets は asset の名前の並びです（例: [\"gmo.fx.usdjpy.m1\", \"gmo.fx.eurjpy.m1\"]）",
        )
    };
    let assets = object
        .get("assets")
        .and_then(Value::as_array)
        .filter(|assets| !assets.is_empty())
        .ok_or_else(shape)?;
    if assets.len() > MAX_PAIRS {
        return Err(invalid(format!("assets は{MAX_PAIRS}個までです")));
    }
    let mut pairs: Vec<&'static str> = Vec::new();
    for asset in assets {
        let name = asset.as_str().ok_or_else(shape)?;
        let pair = minute_pair_of(name).ok_or_else(|| {
            QqlError::new(
                "FX_ASSET_NOT_FOUND",
                format!("{name} という為替・暗号資産の1分足の asset はありません"),
            )
        })?;
        if pairs.contains(&pair) {
            return Err(invalid(format!("assets に {name} が2回あります")));
        }
        pairs.push(pair);
    }
    // The conditions differ (a crypto asset's spread and carry are the query's), so one
    // query is of one market.
    let crypto = pairs
        .iter()
        .filter(|pair| qrp_data::CRYPTO_SYMBOLS.contains(pair))
        .count();
    if crypto != 0 && crypto != pairs.len() {
        return Err(invalid(
            "assets に為替（gmo.fx）と暗号資産（gmo.crypto）を混ぜられません（スプレッドと持ち越しの条件が違うため。問い合わせを分けます）",
        ));
    }
    // The order written does not change what is asked: the pairs go in their own order.
    let pairs: Vec<&'static str> = qrp_data::FX_REAL_PAIRS
        .into_iter()
        .chain(qrp_data::CRYPTO_SYMBOLS)
        .filter(|pair| pairs.contains(pair))
        .collect();
    // The hours of a pair of its own (`hours_by_asset`), instead of the query's `hours`.
    let own_hours = match object.get("hours_by_asset") {
        None | Some(Value::Null) => None,
        Some(Value::Object(by)) if !by.is_empty() => {
            let mut own = Map::new();
            for pair in &pairs {
                let asset = minute_asset_of(pair);
                if let Some(hours) = by.get(&asset) {
                    let written = crate::fx_trial::hours_written(hours)?.ok_or_else(|| {
                        invalid(format!("hours_by_asset の {asset} に時間帯がありません"))
                    })?;
                    own.insert(asset, written);
                }
            }
            if let Some(other) = by.keys().find(|asset| !own.contains_key(*asset)) {
                return Err(invalid(format!(
                    "hours_by_asset の {other} は assets にありません"
                )));
            }
            Some(own)
        }
        _ => {
            return Err(invalid(
                "hours_by_asset は {asset の名前: hours と同じ形, …} です（書いたペアは、そのペアの時間帯で試算します。書かないペアは hours、無ければ時間帯なし）",
            ));
        }
    };
    Ok((pairs, own_hours))
}

/// Checks the query and names the trial of each pair. `trial` compiles one `fx_trial` query
/// (the Service's takes the rules of a saved Strategy named by `strategy`).
pub fn compile(
    query: &Value,
    trial: &dyn Fn(&Value) -> Result<FxTrial, QqlError>,
) -> Result<FxTrialPairs, QqlError> {
    let object = query
        .as_object()
        .ok_or_else(|| invalid("query はオブジェクトです"))?;
    if let Some(key) = NOT_TAKEN
        .iter()
        .find(|key| object.get(**key).is_some_and(|v| !v.is_null()))
    {
        return Err(invalid(format!(
            "fx_trial_pairs に {key} は書けません（ペアは assets に並べます。取引の一覧と表は、1ペアずつの fx_trial で見ます）"
        )));
    }
    let (pairs, own_hours) = written(object)?;
    let common_hours = crate::fx_trial::hours_written(object.get("hours").unwrap_or(&Value::Null))?;
    let mut trials = Vec::new();
    for pair in &pairs {
        let mut one = object.clone();
        one.remove("assets");
        one.remove("hours_by_asset");
        if let Some(hours) = own_hours
            .as_ref()
            .and_then(|own| own.get(&minute_asset_of(pair)))
        {
            one.insert("hours".into(), hours.clone());
        }
        one.insert("kind".into(), json!("fx_trial"));
        one.insert("asset".into(), json!(minute_asset_of(pair)));
        // No list of trades is read: the least the trial takes.
        one.insert("limit".into(), json!(1));
        trials.push(trial(&Value::Object(one))?);
    }
    let mut canonical =
        trials[0].canonical.as_object().cloned().ok_or_else(|| {
            QqlError::new("QQL_INTERNAL", "fx_trial の正規形がオブジェクトでない")
        })?;
    for key in NOT_TAKEN {
        canonical.remove(key);
    }
    // Rules that read the pair's own currencies (`rate(base, jpy)`, fx_rate.rs) are written
    // out differently for each pair, so one pair's are not the query's: the query keeps them
    // as written, or leaves them to the saved Strategy it names (which gives them again).
    let rules = |trial: &FxTrial| RULES.map(|key| trial.canonical[key].clone());
    if trials.iter().any(|trial| rules(trial) != rules(&trials[0])) {
        for key in RULES {
            match object.get(key) {
                Some(written) if !canonical.contains_key("strategy") => {
                    canonical.insert(key.into(), written.clone());
                }
                _ => {
                    canonical.remove(key);
                }
            }
        }
    }
    // The first pair's hours may be its own: the query keeps what it wrote for all, and for each.
    canonical.remove("hours");
    if let Some(hours) = common_hours {
        canonical.insert("hours".into(), hours);
    }
    if let Some(own) = own_hours {
        canonical.insert("hours_by_asset".into(), Value::Object(own));
    }
    canonical.insert("kind".into(), json!("fx_trial_pairs"));
    canonical.insert(
        "assets".into(),
        json!(pairs.iter().map(|p| minute_asset_of(p)).collect::<Vec<_>>()),
    );
    let canonical = Value::Object(canonical);
    Ok(FxTrialPairs {
        id: crate::query::hex(&Sha256::digest(canonical.to_string().as_bytes())),
        canonical,
        trials,
    })
}

/// The counts and sums of one summary of an `fx_trial` (`all`, `long` or `short`).
#[derive(Clone, Copy, Default)]
struct Sums {
    trades: u64,
    wins: u64,
    losses: u64,
    sum_return: f64,
    sum_pips: f64,
    gross_profit: f64,
    gross_loss: f64,
    /// The bars held, of every trade: `mean_bars × trades`.
    bars: f64,
}

impl Sums {
    fn add(&mut self, summary: &Value) {
        let count = |key: &str| summary[key].as_u64().unwrap_or(0);
        let sum = |key: &str| summary[key].as_f64().unwrap_or(0.0);
        let trades = count("trades");
        self.trades += trades;
        self.wins += count("wins");
        self.losses += count("losses");
        self.sum_return += sum("sum_return");
        self.sum_pips += sum("sum_pips");
        self.gross_profit += sum("gross_profit");
        self.gross_loss += sum("gross_loss");
        self.bars += sum("mean_bars") * trades as f64;
    }

    fn json(&self) -> Value {
        let n = self.trades as f64;
        let per_trade = |sum: f64| (self.trades > 0).then(|| sum / n);
        json!({
            "trades": self.trades,
            "wins": self.wins,
            "losses": self.losses,
            "win_rate": per_trade(self.wins as f64),
            "sum_return": self.sum_return,
            "mean_return": per_trade(self.sum_return),
            "sum_pips": self.sum_pips,
            "mean_pips": per_trade(self.sum_pips),
            "gross_profit": self.gross_profit,
            "gross_loss": self.gross_loss,
            "profit_factor": (self.gross_loss > 0.0).then(|| self.gross_profit / self.gross_loss),
            "mean_bars": per_trade(self.bars),
        })
    }
}

/// The results of the pairs' trials (each an `fx_trial` result, in the order of the trials)
/// set side by side, and their sums.
pub fn combine(results: &[Value]) -> Value {
    const SIDES: [&str; 3] = ["all", "long", "short"];
    let mut together = [Sums::default(); 3];
    // Whether any pair's trial has the side (a side not written is null in every trial).
    let mut written = [false; 3];
    // By the month a trade was closed in: trades, the sum of the returns, the sum of the pips.
    let mut months: BTreeMap<String, (u64, f64, f64)> = BTreeMap::new();
    let mut pairs = Vec::new();
    for result in results {
        for (n, side) in SIDES.iter().enumerate() {
            let summary = &result["summary"][*side];
            if !summary.is_null() {
                written[n] = true;
                together[n].add(summary);
            }
        }
        for row in result["monthly"]["rows"].as_array().into_iter().flatten() {
            let cell = months
                .entry(row[0].as_str().unwrap_or_default().to_owned())
                .or_default();
            cell.0 += row[1].as_u64().unwrap_or(0);
            cell.1 += row[2].as_f64().unwrap_or(0.0);
            cell.2 += row[7].as_f64().unwrap_or(0.0);
        }
        let mut pair = Map::new();
        for key in [
            "asset",
            "pair",
            "pip_size",
            "summary",
            "open_position",
            "unknown_entries",
            "unknown_exits",
            "held",
        ] {
            pair.insert(key.into(), result[key].clone());
        }
        pair.insert("trades".into(), result["total_rows"].clone());
        pairs.push(Value::Object(pair));
    }
    let summary: Map<String, Value> = SIDES
        .iter()
        .enumerate()
        .map(|(n, side)| {
            let value = if written[n] {
                together[n].json()
            } else {
                Value::Null
            };
            ((*side).to_owned(), value)
        })
        .collect();
    json!({
        "kind": "fx_trial_pairs",
        "frame": results.first().map_or(Value::Null, |r| r["frame"].clone()),
        "summary": summary,
        "monthly": {
            "columns": ["month", "trades", "sum_return", "sum_pips"],
            "rows": months
                .into_iter()
                .map(|(month, (trades, sum, pips))| json!([month, trades, sum, pips]))
                .collect::<Vec<_>>(),
        },
        "pairs": pairs,
        "notes": [
            "規則と約定は fx_trial と同じで、ペアごとに別々に試算します（建玉はペアごとに1つ、1単位。ペアをまたぐ資金・証拠金は入っていません）",
            "全ペアの要約は、ペアごとの件数と合計を足したものだけです（中央値・最大の落ち込み・連敗は、ペアをまたぐ取引の順番が要るので出しません）。pips は1pipの大きさがペアで違うまま足しています",
            "ペアを増やして成績の良いペアだけを選ぶと、試した数が増えます。全ペアの要約は、同じ規則をどのペアにも当てた結果として読みます",
            "取引の一覧・日ごとの足は、1ペアずつの fx_trial で見ます",
        ],
    })
}
