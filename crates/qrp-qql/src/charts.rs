//! The charts of a saved result (docs/spec/qql.md §3.1): what each chart draws, computed
//! once from the result and its series, so that the result page and the conversation's
//! images draw the same values with the same units and the same unknown values. A chart is
//! JSON: `id`, `kind`, `title`, the value `unit` and the kind's data:
//!
//! - `bars`: `categories` (the x labels) and `series` (`name`, `values`, one per category,
//!   null when unknown).
//! - `dist`: `windows` (each window's `part` and days `at`) and `rows` (`label`, `bench` for
//!   a benchmark, `p05`, `p25`, `median`, `p75`, `p95` and `values`: each window's value).
//! - `band`: `sessions`, `windows`, `at` (the sessions drawn), `band` (`median`, `p05`, `p95`)
//!   and `curves` (a window's `values`, its `part`, days `at` and `total_return`), all as the
//!   change from the initial cash.
//! - `scatter`: `x` and `y` (the axes' names), `x_unit`, and `points` (`x`, `y`, `part`, `at`).
//!
//! The unit is `percent` (a return or a share, drawn ×100 with %), `count` or `plain`.

use serde_json::{Map, Value, json};

/// The most categories of a bar chart: a table with more groups (a `date` or `code` key)
/// has no chart.
pub const MAX_CATEGORIES: usize = 100;

/// Which charts to define. A run's charts (its equity bundle and its sells) grow with the
/// runs of `vary`, so the list beside a result names them and a run's are defined apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    /// Every chart.
    All,
    /// Every chart in the order of [`Scope::All`], but each run's only by its `id`, `kind`
    /// and `title`.
    Listed,
    /// Run `r`'s charts only.
    Run(usize),
}

impl Scope {
    /// Whether a chart of no run is defined.
    fn shared(self) -> bool {
        !matches!(self, Scope::Run(_))
    }

    /// Run `r`'s chart: defined (`Some(chart)`), named only, or left out (`None`).
    fn of_run(
        self,
        r: usize,
        chart: impl FnOnce() -> Value,
        id: String,
        kind: &str,
        title: String,
    ) -> Option<Value> {
        match self {
            Scope::All => Some(chart()),
            Scope::Run(only) if only == r => Some(chart()),
            Scope::Run(_) => None,
            Scope::Listed => Some(json!({"id": id, "kind": kind, "title": title})),
        }
    }
}

/// The charts of a saved result (`saved` as `Results` keeps it, with its `series`).
pub fn charts(saved: &Value) -> Vec<Value> {
    charts_with(saved, Scope::All)
}

/// The charts of `scope`.
pub fn charts_with(saved: &Value, scope: Scope) -> Vec<Value> {
    let result = &saved["result"];
    if result["kind"] == "portfolio" {
        portfolio(result, &saved["series"], scope)
    } else if result["kind"] == "instruments"
        || result["kind"] == "fx_bars"
        || result["kind"] == "fx_search"
        || result["kind"] == "fx_trial"
    {
        // No chart yet: the result is read as numbers.
        Vec::new()
    } else if scope.shared() {
        search(saved, result)
    } else {
        Vec::new()
    }
}

/// The run of a run's chart id (`equity:<r>`, `sell_reasons:<r>`,
/// `sell_reason_windows:<r>:<k>`).
pub fn chart_run(id: &str) -> Option<usize> {
    let rest = id
        .strip_prefix("equity:")
        .or_else(|| id.strip_prefix("sell_reasons:"))
        .or_else(|| id.strip_prefix("sell_reason_windows:"))?;
    rest.split(':').next()?.parse().ok()
}

/// The chart `id` of a saved result, or `None` when it has none of that id.
pub fn chart(saved: &Value, id: &str) -> Option<Value> {
    charts(saved).into_iter().find(|c| c["id"] == id)
}

/// The unit of an aggregate: counts, correlations and t are not returns; a share above 0
/// is a share; anything else over a measured column is a return.
fn unit_of(agg: &str, measures: &[String]) -> &'static str {
    let head = agg.split('(').next().unwrap_or_default().trim();
    match head {
        "count" | "days" | "known" => "count",
        "rank_corr" | "t_nonoverlap" => "plain",
        "win" => "percent",
        _ if measures.iter().any(|m| mentions(agg, m)) => "percent",
        _ => "plain",
    }
}

/// Whether `text` uses the name `name` (not as part of a longer name).
fn mentions(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// The bar charts of a search's (or template's) tables: per table grouped by one key with
/// at most [`MAX_CATEGORIES`] groups, all of them returned (not truncated), one chart per
/// aggregate that is not a count.
fn search(saved: &Value, result: &Value) -> Vec<Value> {
    // The search that ran: the expanded one of a template, else the query itself.
    let search = match saved["result"].get("expanded") {
        Some(expanded) => expanded,
        None => &saved["query"],
    };
    let mut measures: Vec<String> = search["measure"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    measures.sort();
    let mut tables = vec![(
        "main".to_owned(),
        search["group_by"].clone(),
        search["agg"].clone(),
        result,
    )];
    for (k, table) in result["tables"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let asked = &search["tables"][k];
        tables.push((
            table["name"].as_str().unwrap_or_default().to_owned(),
            asked["group_by"].clone(),
            asked["agg"].clone(),
            table,
        ));
    }
    let mut out = Vec::new();
    for (name, group_by, agg, table) in tables {
        let (Some([key]), Some(agg)) = (group_by.as_array().map(Vec::as_slice), agg.as_object())
        else {
            continue;
        };
        let Some(key) = key.as_str() else { continue };
        let columns: Vec<&str> = table["columns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let rows = table["rows"].as_array().cloned().unwrap_or_default();
        let Some(k) = columns.iter().position(|c| *c == key) else {
            continue;
        };
        // A table cut by `limit` would chart only the groups that came back.
        let groups = table["total_groups"].as_u64().unwrap_or(rows.len() as u64);
        if rows.is_empty()
            || table["truncated"] == true
            || groups > MAX_CATEGORIES as u64
            || rows.len() > MAX_CATEGORIES
        {
            continue;
        }
        let categories: Vec<String> = rows.iter().map(|r| label(&r[k])).collect();
        for (c, column) in columns.iter().enumerate() {
            let Some(expr) = agg.get(*column).and_then(Value::as_str) else {
                continue;
            };
            let unit = unit_of(expr, &measures);
            if unit == "count" {
                continue;
            }
            out.push(json!({
                "id": format!("{name}:{column}"),
                "kind": "bars",
                "title": format!("{column} = {expr}（{key} ごと）"),
                "unit": unit,
                "x": key,
                "categories": categories,
                "series": [{"name": column, "values": rows.iter().map(|r| r[c].as_f64()).collect::<Vec<_>>()}],
            }));
        }
    }
    out
}

fn label(v: &Value) -> String {
    match v {
        Value::Null => "—".into(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// A run's name: its labels on the axes of `vary`, or its cash without axes, as the result
/// page names it (`runLabel`).
pub fn run_labels(runs: &[Value]) -> Vec<String> {
    runs.iter()
        .enumerate()
        .map(|(r, run)| {
            let mut parts = Vec::new();
            if let Some(labels) = run["labels"].as_object() {
                parts.push(
                    labels
                        .iter()
                        .map(|(k, v)| format!("{k}={}", label_text(v)))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            if parts.is_empty() {
                let cash = run["initial_cash"]
                    .as_str()
                    .and_then(|c| c.parse::<f64>().ok())
                    .or(run["initial_cash"].as_f64())
                    .unwrap_or(0.0);
                parts.push(format!("{}円", yen(cash)));
            }
            // The run's index leads a name of runs that differ: a long name is cut at its
            // tail where it is drawn, and the index is also the `run` of `qql_window`.
            if runs.len() > 1 {
                format!("#{r} {}", parts.join("・"))
            } else {
                parts.join("・")
            }
        })
        .collect()
}

/// A label as the result page writes it: a text as it is, a whole number without `.0`
/// (`m=4`, not `m=4.0`).
fn label_text(v: &Value) -> String {
    match v.as_f64() {
        Some(x) if v.is_f64() && x.fract() == 0.0 && x.abs() < 1e15 => format!("{x:.0}"),
        None if v.is_string() => v.as_str().unwrap_or_default().to_owned(),
        _ => v.to_string(),
    }
}

/// An amount of yen with thousands separators.
fn yen(v: f64) -> String {
    let digits = format!("{:.0}", v.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if v < 0.0 { format!("-{out}") } else { out }
}

/// The charts of a portfolio: the windows' returns per run and benchmark, each run's
/// equity bundle (when the series is saved), the split and each run's sells by reason.
fn portfolio(result: &Value, series: &Value, scope: Scope) -> Vec<Value> {
    let runs = result["runs"].as_array().map_or(&[][..], Vec::as_slice);
    let rows = result["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let labels = run_labels(runs);
    let part = |row: &Value| row["part"].as_str().unwrap_or("none").to_owned();
    let days = |row: &Value| {
        format!(
            "{}〜{}",
            row["from"].as_str().unwrap_or_default(),
            row["to"].as_str().unwrap_or_default()
        )
    };
    let mut out = Vec::new();
    if scope.shared() {
        let dist_row = |label: &str, d: &Value, values: Vec<Option<f64>>| {
            json!({
                "label": label,
                "p05": d["p05"], "p25": d["p25"], "median": d["median"], "p75": d["p75"], "p95": d["p95"],
                "values": values,
            })
        };
        let mut dist_rows: Vec<Value> = runs
            .iter()
            .enumerate()
            .map(|(r, run)| {
                dist_row(
                    &labels[r],
                    &run["total_return"],
                    rows.iter()
                        .map(|row| row["runs"][r]["total_return"].as_f64())
                        .collect(),
                )
            })
            .collect();
        for (key, name) in [
            ("mkt_capw_return", "市場（時価総額加重）"),
            ("budget_capw_return", "予算内（時価総額加重）"),
        ] {
            let mut row = dist_row(
                name,
                &result["benchmarks"][key],
                rows.iter().map(|row| row[key].as_f64()).collect(),
            );
            row["bench"] = json!(true);
            dist_rows.push(row);
        }
        out.push(json!({
            "id": "distribution",
            "kind": "dist",
            "title": format!("窓ごとの成績の分布（{}本、各{}営業日）", result["windows"], result["sessions"]),
            "unit": "percent",
            "windows": rows.iter().map(|row| json!({"part": part(row), "at": days(row)})).collect::<Vec<_>>(),
            "rows": dist_rows,
        }));
    }
    for (r, equity) in series["equity"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        // The change from the initial cash, to the 5 decimals the series keeps.
        let shift = |vs: &Value| -> Vec<Option<f64>> {
            vs.as_array()
                .into_iter()
                .flatten()
                .map(|v| v.as_f64().map(|v| ((v - 1.0) * 1e5).round() / 1e5))
                .collect()
        };
        let title = format!(
            "資産曲線の束（{}、初期資金からの増減）",
            labels.get(r).cloned().unwrap_or_default()
        );
        let id = format!("equity:{r}");
        let chart = || {
            json!({
                "id": id,
                "kind": "band",
                "title": title,
                "unit": "percent",
                "sessions": equity["sessions"],
                "windows": result["windows"],
                "at": equity["at"],
                "band": {
                    "median": shift(&equity["band"]["median"]),
                    "p05": shift(&equity["band"]["p05"]),
                    "p95": shift(&equity["band"]["p95"]),
                },
                "curves": equity["curves"].as_array().into_iter().flatten().map(|c| {
                    let row = c["window"].as_u64().and_then(|w| rows.get(w as usize));
                    json!({
                        "values": shift(&c["values"]),
                        "part": row.map_or("none".to_owned(), part),
                        "at": row.map(days),
                        "total_return": row.map_or(Value::Null, |row| row["runs"][r]["total_return"].clone()),
                    })
                }).collect::<Vec<_>>(),
            })
        };
        out.extend(scope.of_run(r, chart, id.clone(), "band", title.clone()));
    }
    if let Some(split) = result["split"].as_object().filter(|_| scope.shared()) {
        let parts: Vec<&Value> = split
            .get("runs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        out.push(json!({
            "id": "split",
            "kind": "bars",
            "title": format!("学びの部と評価の部の中央値（{} で分ける）", split.get("at").map(label).unwrap_or_default()),
            "unit": "percent",
            "x": "流し方",
            "categories": labels,
            "series": [
                {"name": "学びの部", "values": parts.iter().map(|p| p["learn"]["median"].as_f64()).collect::<Vec<_>>()},
                {"name": "評価の部", "values": parts.iter().map(|p| p["test"]["median"].as_f64()).collect::<Vec<_>>()},
            ],
        }));
    }
    for (r, run) in runs.iter().enumerate() {
        let Some(reasons) = run["sell_reasons"].as_array() else {
            continue;
        };
        let id = format!("sell_reasons:{r}");
        let title = format!("売りの理由ごとの取引（{}）", labels[r]);
        let chart = || {
            let categories: Vec<String> = reasons
                .iter()
                .map(|reason| {
                    format!(
                        "{}（取引{}件）",
                        reason["reason"].as_str().unwrap_or_default(),
                        reason["trades"]
                    )
                })
                .collect();
            json!({
                "id": id,
                "kind": "bars",
                "title": title,
                "unit": "percent",
                "x": "理由",
                "categories": categories,
                "series": [
                    {"name": "平均リターン", "values": reasons.iter().map(|x| x["mean_trade_return"].as_f64()).collect::<Vec<_>>()},
                    {"name": "勝率", "values": reasons.iter().map(|x| x["trade_win_rate"].as_f64()).collect::<Vec<_>>()},
                ],
            })
        };
        out.extend(scope.of_run(r, chart, id.clone(), "bars", title.clone()));
        // Per window, the trades of each reason against the window's return.
        for (k, reason) in reasons.iter().enumerate() {
            let id = format!("sell_reason_windows:{r}:{k}");
            let title = format!(
                "窓ごと: 「{}」の取引数×成績（{}）",
                reason["reason"].as_str().unwrap_or_default(),
                labels[r]
            );
            let chart = || {
                let points: Vec<Value> = rows
                    .iter()
                    .filter_map(|row| {
                        let y = row["runs"][r]["total_return"].as_f64()?;
                        let x = row["runs"][r]["sell_reason_trades"][k].as_u64()?;
                        Some(json!({"x": x, "y": y, "part": part(row), "at": days(row)}))
                    })
                    .collect();
                json!({
                    "id": id,
                    "kind": "scatter",
                    "title": title,
                    "unit": "percent",
                    "x": "取引数（件）",
                    "x_unit": "count",
                    "y": "窓の成績",
                    "points": points,
                })
            };
            out.extend(scope.of_run(r, chart, id.clone(), "scatter", title.clone()));
        }
    }
    out
}

/// The charts' ids, kinds and titles: what `qql_chart` and the result page list.
pub fn index(charts: &[Value]) -> Vec<Value> {
    charts
        .iter()
        .map(|c| {
            let mut m = Map::new();
            for key in ["id", "kind", "title"] {
                m.insert(key.into(), c[key].clone());
            }
            Value::Object(m)
        })
        .collect()
}

/// What a chart draws, as values to read beside its image (`qql_chart`): the bars' values,
/// the distribution's percentiles (with the number of windows) and the band's last session.
pub fn summary(chart: &Value) -> Value {
    let mut out = Map::new();
    for key in ["id", "kind", "title", "unit"] {
        out.insert(key.into(), chart[key].clone());
    }
    match chart["kind"].as_str() {
        Some("bars") => {
            for key in ["x", "categories", "series"] {
                out.insert(key.into(), chart[key].clone());
            }
        }
        Some("dist") => {
            let rows = chart["rows"].as_array().into_iter().flatten().map(|row| {
                json!({
                    "label": row["label"],
                    "windows": row["values"].as_array().map_or(0, |v| v.iter().filter(|v| !v.is_null()).count()),
                    "p05": row["p05"], "p25": row["p25"], "median": row["median"],
                    "p75": row["p75"], "p95": row["p95"],
                })
            });
            out.insert("rows".into(), Value::Array(rows.collect()));
        }
        Some("band") => {
            let last = |key: &str| {
                chart["band"][key]
                    .as_array()
                    .and_then(|v| v.last().cloned())
            };
            out.insert("sessions".into(), chart["sessions"].clone());
            out.insert("windows".into(), chart["windows"].clone());
            out.insert(
                "curves".into(),
                json!(chart["curves"].as_array().map_or(0, Vec::len)),
            );
            out.insert(
                "last".into(),
                json!({
                    "at": chart["at"].as_array().and_then(|v| v.last().cloned()),
                    "median": last("median"), "p05": last("p05"), "p95": last("p95"),
                }),
            );
        }
        Some("scatter") => {
            for key in ["x", "x_unit", "y", "points"] {
                out.insert(key.into(), chart[key].clone());
            }
        }
        _ => {}
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_follow_the_aggregate() {
        let measures = ["xr".to_owned()];
        assert_eq!(unit_of("count()", &measures), "count");
        assert_eq!(unit_of("days()", &measures), "count");
        assert_eq!(unit_of("rank_corr(r5, xr)", &measures), "plain");
        assert_eq!(
            unit_of("t_nonoverlap(daily_mean(xr), 5)", &measures),
            "plain"
        );
        assert_eq!(unit_of("win(xr)", &measures), "percent");
        assert_eq!(unit_of("daily_mean(xr)", &measures), "percent");
        // `xr` inside a longer name is not the measure.
        assert_eq!(unit_of("mean(xr5)", &measures), "plain");
        assert_eq!(unit_of("mean(r5)", &measures), "plain");
    }

    #[test]
    fn a_search_charts_each_table_grouped_by_one_key() {
        let rows: Vec<Value> = (0..3)
            .map(|k| json!([k + 1, 10, 0.01 * k as f64, 0.1]))
            .collect();
        let many: Vec<Value> = (0..=MAX_CATEGORIES).map(|k| json!([k, 0.1])).collect();
        let saved = json!({
            "query": {
                "measure": {"xr": "fwd_excess(3)"},
                "group_by": ["bucket(r5, 3)"],
                "agg": {"n": "count()", "q": "daily_mean(xr)", "ic": "rank_corr(r5, xr)"},
                "tables": [
                    {"name": "by_year", "group_by": ["year(date)"], "agg": {"q": "daily_mean(xr)"}},
                    {"name": "by_day", "group_by": ["date"], "agg": {"q": "daily_mean(xr)"}},
                    {"name": "two", "group_by": ["year(date)", "bucket(r5, 3)"], "agg": {"q": "daily_mean(xr)"}},
                    {"name": "cut", "group_by": ["code"], "agg": {"q": "daily_mean(xr)"}},
                ],
            },
            "result": {
                "kind": "search",
                "columns": ["bucket(r5, 3)", "n", "q", "ic"],
                "rows": rows,
                "tables": [
                    {"name": "by_year", "columns": ["year(date)", "q"], "rows": [[2024, 0.01], [2025, null]]},
                    {"name": "by_day", "columns": ["date", "q"], "rows": many},
                    {"name": "two", "columns": ["year(date)", "bucket(r5, 3)", "q"], "rows": [[2024, 1, 0.1]]},
                    {"name": "cut", "columns": ["code", "q"], "rows": [["7203", 0.1]], "total_groups": 150, "truncated": true},
                ],
            },
        });
        let charts = charts(&saved);
        let ids: Vec<&str> = charts.iter().map(|c| c["id"].as_str().unwrap()).collect();
        // No count, no table of more than 100 groups (returned or not), no table of two keys.
        assert_eq!(ids, ["main:q", "main:ic", "by_year:q"]);
        assert_eq!(charts[0]["unit"], "percent");
        assert_eq!(charts[1]["unit"], "plain");
        assert_eq!(charts[0]["categories"], json!(["1", "2", "3"]));
        assert_eq!(charts[2]["series"][0]["values"], json!([0.01, null]));
        assert_eq!(chart(&saved, "by_year:q").unwrap(), charts[2]);
        assert_eq!(chart(&saved, "by_day:q"), None);
        assert_eq!(
            index(&charts)[1],
            json!({"id": "main:ic", "kind": "bars", "title": charts[1]["title"]})
        );
        assert_eq!(summary(&charts[2])["series"], charts[2]["series"]);
    }

    #[test]
    fn a_portfolio_charts_windows_equity_split_and_sells() {
        let dist = json!({"p05": -0.1, "p25": 0.0, "median": 0.05, "p75": 0.1, "p95": 0.2});
        let run = |k: u32| {
            json!({"labels": {"k": k}, "initial_cash": "1000000", "settings": null, "max_positions": null,
                   "total_return": dist,
                   "sell_reasons": [{"reason": "損切り", "trades": 4, "mean_trade_return": -0.05, "trade_win_rate": 0.0}]})
        };
        let saved = json!({
            "result": {
                "kind": "portfolio", "windows": 2, "sessions": 3,
                "runs": [run(1), run(2)],
                "rows": [
                    {"part": "learn", "from": "2024-01-04", "to": "2024-01-08",
                     "runs": [{"total_return": 0.1, "sell_reason_trades": [3]}, {"total_return": 0.2, "sell_reason_trades": [1]}],
                     "mkt_capw_return": 0.05, "budget_capw_return": null},
                    {"part": "test", "from": "2025-01-06", "to": "2025-01-08",
                     "runs": [{"total_return": -0.1, "sell_reason_trades": [null]}, {"total_return": null, "sell_reason_trades": [0]}],
                     "mkt_capw_return": 0.0, "budget_capw_return": 0.01},
                ],
                "benchmarks": {"mkt_capw_return": dist, "budget_capw_return": dist},
                "split": {"at": "2025-01-01", "runs": [
                    {"learn": {"median": 0.1}, "test": {"median": -0.1}},
                    {"learn": {"median": 0.2}, "test": {"median": null}},
                ]},
            },
            "series": {"equity": [{"sessions": 3, "at": [0, 2],
                "band": {"median": [1.0, 1.1], "p05": [1.0, 0.9], "p95": [1.0, 1.3]},
                "curves": [{"window": 0, "values": [1.0, 1.2]}, {"window": 1, "values": [1.0, null]}]}]},
        });
        let charts = charts(&saved);
        let ids: Vec<&str> = charts.iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "distribution",
                "equity:0",
                "split",
                "sell_reasons:0",
                "sell_reason_windows:0:0",
                "sell_reasons:1",
                "sell_reason_windows:1:0"
            ]
        );
        let rows = &charts[0]["rows"];
        assert_eq!(rows[0]["label"], "#0 k=1");
        assert_eq!(label_text(&json!(4.0)), "4");
        assert_eq!(label_text(&json!(2.5)), "2.5");
        assert_eq!(label_text(&json!("top20")), "top20");
        assert_eq!(rows[1]["values"], json!([0.2, null]));
        assert_eq!(
            charts[0]["windows"][1],
            json!({"part": "test", "at": "2025-01-06〜2025-01-08"})
        );
        assert_eq!(rows[3]["label"], "予算内（時価総額加重）");
        // The equity is drawn as the change from the initial cash.
        assert_eq!(charts[1]["band"]["p95"], json!([0.0, 0.3]));
        assert_eq!(
            charts[1]["curves"][1],
            json!({"values": [0.0, null], "part": "test", "at": "2025-01-06〜2025-01-08", "total_return": -0.1})
        );
        assert_eq!(charts[1]["windows"], 2);
        assert_eq!(charts[2]["series"][1]["values"], json!([-0.1, null]));
        assert_eq!(charts[3]["categories"], json!(["損切り（取引4件）"]));
        // Per window, the trades of the reason against the return; a window without a return is left out.
        assert_eq!(
            charts[6]["points"],
            json!([{"x": 1, "y": 0.2, "part": "learn", "at": "2024-01-04〜2024-01-08"}])
        );
        // A window whose count of the reason is unknown is left out too, not drawn as 0.
        assert_eq!(
            charts[4]["points"],
            json!([{"x": 3, "y": 0.1, "part": "learn", "at": "2024-01-04〜2024-01-08"}])
        );
        assert_eq!(summary(&charts[4])["points"], charts[4]["points"]);

        // The list beside a result names the bundle only; a bundle is defined on its own.
        let listed = charts_with(&saved, Scope::Listed);
        let ids_of =
            |list: &[Value]| -> Vec<Value> { list.iter().map(|c| c["id"].clone()).collect() };
        assert_eq!(ids_of(&listed), ids_of(&charts));
        for n in [1, 3, 4, 5, 6] {
            assert_eq!(listed[n], index(&charts[n..=n])[0]);
        }
        assert_eq!(listed[0], charts[0]);
        assert_eq!(listed[2], charts[2]);
        assert_eq!(rows[2]["bench"], true);
        assert_eq!(rows[0].get("bench"), None);
        // A run's charts are defined apart, all of them at once.
        let only = charts_with(&saved, Scope::Run(0));
        assert_eq!(
            only,
            [charts[1].clone(), charts[3].clone(), charts[4].clone()]
        );
        assert_eq!(
            charts_with(&saved, Scope::Run(1)),
            [charts[5].clone(), charts[6].clone()]
        );
        assert_eq!(chart_run("equity:12"), Some(12));
        assert_eq!(chart_run("sell_reasons:3"), Some(3));
        assert_eq!(chart_run("sell_reason_windows:4:1"), Some(4));
        assert_eq!(chart_run("split"), None);

        let dist_summary = summary(&charts[0]);
        assert_eq!(dist_summary["rows"][0]["windows"], 2);
        assert_eq!(dist_summary["rows"][0]["median"], 0.05);
        assert_eq!(dist_summary["rows"][1]["windows"], 1);
        assert_eq!(dist_summary["rows"][0].get("values"), None);
        let band = summary(&charts[1]);
        assert_eq!(band["curves"], 2);
        assert_eq!(band["last"]["at"], 2);
        assert_eq!(band["last"]["median"], charts[1]["band"]["median"][1]);
    }

    #[test]
    fn runs_are_named_by_their_labels() {
        let runs = [
            json!({"labels": {"k": 1, "band": "top20"}, "initial_cash": "100000", "settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 5}, "max_positions": 10}),
            json!({"labels": {"k": 2, "band": "top20"}, "initial_cash": "200000", "settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 5}, "max_positions": null}),
        ];
        assert_eq!(
            run_labels(&runs),
            ["#0 band=top20 k=1", "#1 band=top20 k=2"]
        );
        assert_eq!(
            run_labels(&[json!({"initial_cash": 1000000})]),
            ["1,000,000円"]
        );
    }
}
