//! The evening report (docs/spec/trading.md §8.1): after the daily compute has advanced the
//! operations, one text for the Data Plane's last day D (the benchmarks' day, the
//! operations ranked by their return since the start, D's fills, the next orders and what
//! needs a look, among it the stop of an advance and the days that went on without BUYs, told
//! as they are), kept in `reports/<D>.json` and sent by [`Notifier`]. A day's report is made and
//! sent once.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use qrp_data::{ClassificationColumns, Date, View};
use qrp_qql::benchmark::{self, Benchmark};
use qrp_strategy::{JournalEntry, Operation, OperationStore, PreviewArea, operation_notice};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clock;
use crate::error::{Error, Result};
use crate::http::Response;
use crate::notify::Notifier;
use crate::setup;

/// A day's report as kept.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Report {
    pub day: String,
    pub created_at: String,
    pub text: String,
    /// Each channel's outcome (notify.rs).
    pub sent: Value,
}

fn dir(data_root: &Path) -> PathBuf {
    data_root.join("reports")
}

fn path(data_root: &Path, day: Date) -> PathBuf {
    dir(data_root).join(format!("{day}.json"))
}

/// The daily compute's step after the Tradings' advance, within the compute slot: makes D's
/// report unless it exists and keeps it unsent. `None` when D's report exists, there is no
/// data, or making it failed (logged).
pub fn make(data_root: &Path) -> Option<(PathBuf, Report)> {
    match made(data_root) {
        Ok(Some(made)) => Some(made),
        Ok(None) => {
            eprintln!("{}", json!({"event": "report", "outcome": "UP_TO_DATE"}));
            None
        }
        Err(error) => {
            eprintln!("{}", json!({"event": "report", "error": error.to_string()}));
            None
        }
    }
}

/// Sends a report [`make`] kept, outside the compute slot, and records each channel's
/// outcome. At most once: it is kept before it is sent, so a day is never made or sent again
/// (trading.md §8.2). One JSON log line.
pub fn send(data_root: &Path, notifier: &Notifier, (path, mut report): (PathBuf, Report)) {
    report.sent = notifier.send_all(
        data_root,
        &format!("{} {} 夕方のレポート", crate::brand::SHORT, report.day),
        &report.text,
    );
    let line = match setup::write_json(&path, &report) {
        Ok(()) => json!({"event": "report", "day": report.day, "sent": report.sent}),
        Err(error) => json!({"event": "report", "day": report.day, "sent": report.sent,
                             "error": error.to_string()}),
    };
    eprintln!("{line}");
}

fn made(data_root: &Path) -> Result<Option<(PathBuf, Report)>> {
    let mut view = qrp_data::DataPlane::new(data_root)
        .open_view()
        .map_err(|error| Error::Op(format!("open the Data Plane: {error}")))?;
    let Some(day) = view.daily_market_coverage().map(|c| c.last) else {
        return Ok(None);
    };
    let path = path(data_root, day);
    if path.exists() {
        return Ok(None);
    }
    let text = text(data_root, &mut view, day)?;
    fs::create_dir_all(dir(data_root))
        .map_err(|e| Error::Io(format!("create {}", dir(data_root).display()), e))?;
    let report = Report {
        day: day.to_string(),
        created_at: clock::now_utc(),
        text,
        sent: json!({}),
    };
    setup::write_json(&path, &report)?;
    Ok(Some((path, report)))
}

const WEEKDAYS: [&str; 7] = ["月", "火", "水", "木", "金", "土", "日"];

fn weekday(day: Date) -> &'static str {
    WEEKDAYS[(day.0 + 3).rem_euclid(7) as usize]
}

/// `+1.23%`, `−0.45%` (the minus sign of the sample), `—` when unknown.
fn percent(r: f64) -> String {
    if !r.is_finite() {
        return "—".to_owned();
    }
    let p = r * 100.0;
    if p < 0.0 && format!("{:.2}", -p) != "0.00" {
        format!("−{:.2}%", -p)
    } else {
        format!("+{:.2}%", p.abs())
    }
}

/// `1,234,567`.
fn yen(x: f64) -> String {
    let digits = format!("{:.0}", x.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if x < -0.5 { format!("−{out}") } else { out }
}

/// `100万`, or the yen when not whole ten-thousands.
fn capital(x: f64) -> String {
    if x >= 10_000.0 && (x / 10_000.0).fract() == 0.0 {
        format!("{}万", x / 10_000.0)
    } else {
        yen(x)
    }
}

/// The latest code and name of each instrument (as the Preview context shows them).
fn names(view: &View, ids: &BTreeSet<&str>, until: Date) -> BTreeMap<String, String> {
    let ids: Vec<&str> = ids.iter().copied().collect();
    let classification = view.classification(&ids, Date(i32::MIN), until);
    let mut out = BTreeMap::new();
    for (i, id) in ids.iter().enumerate() {
        let mut latest: Option<(i32, Option<&str>)> = None;
        let chunks = classification.to_vec(i);
        for chunk in &chunks {
            let columns = ClassificationColumns::new(chunk);
            for (row, from) in columns.effective_from.iter().enumerate() {
                if latest.is_none_or(|(d, _)| *from >= d) {
                    latest = Some((*from, columns.name.get(row)));
                }
            }
        }
        if let Some((_, Some(name))) = latest {
            out.insert((*id).to_owned(), name.to_owned());
        }
    }
    out
}

/// One running operation with its journal.
struct Row<'a> {
    operation: &'a Operation,
    name: String,
    initial: f64,
    journal: Vec<JournalEntry>,
}

impl Row<'_> {
    fn last(&self) -> Option<&JournalEntry> {
        self.journal.last()
    }

    fn since_start(&self) -> f64 {
        self.last()
            .map_or(f64::NAN, |e| e.equity / self.initial - 1.0)
    }

    fn previous_day(&self) -> f64 {
        let n = self.journal.len();
        match n {
            0 => f64::NAN,
            1 => self.journal[0].equity / self.initial - 1.0,
            _ => self.journal[n - 1].equity / self.journal[n - 2].equity - 1.0,
        }
    }

    fn label(&self) -> String {
        format!(
            "{} {} 版{} {}",
            self.operation.definition.operation_id,
            self.name,
            self.operation.definition.version,
            capital(self.initial)
        )
    }
}

/// The report's text for day D.
fn text(data_root: &Path, view: &mut View, day: Date) -> Result<String> {
    let store = OperationStore::new(data_root);
    let operations = store
        .list()
        .map_err(|e| Error::Op(format!("operations: {}", e.message)))?;
    let mut rows: Vec<Row> = Vec::new();
    for operation in operations.iter().filter(|o| o.batch_enabled()) {
        let id = &operation.definition.operation_id;
        rows.push(Row {
            operation,
            name: operation
                .definition
                .name
                .clone()
                .or_else(|| crate::operations::strategy_name(data_root, &operation.definition))
                .unwrap_or_else(|| operation.definition.strategy_id.clone()),
            initial: operation
                .definition
                .account
                .initial_cash
                .parse()
                .unwrap_or(f64::NAN),
            journal: store.journal(id).unwrap_or_default(),
        });
    }
    let day_text = day.to_string();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} 夕方のレポート {day_text}（{}）",
        crate::brand::SHORT,
        weekday(day)
    );
    let _ = writeln!(out, "{}", benchmarks(data_root, view, day));

    let _ = writeln!(out, "\n■ 運用 順位（開始来）");
    let mut ranked: Vec<&Row> = rows.iter().collect();
    // NaN (no journal yet) last; ties keep the operations' order.
    ranked.sort_by(|a, b| {
        let (x, y) = (a.since_start(), b.since_start());
        y.partial_cmp(&x)
            .unwrap_or_else(|| x.is_nan().cmp(&y.is_nan()))
    });
    if ranked.is_empty() {
        let _ = writeln!(out, "稼働中の運用はありません");
    }
    for (i, row) in ranked.iter().enumerate() {
        match row.last() {
            Some(last) => {
                let _ = writeln!(
                    out,
                    "{}. {}\n   {}円 前日{} 開始来{} 保有{}",
                    i + 1,
                    row.label(),
                    yen(last.equity),
                    percent(row.previous_day()),
                    percent(row.since_start()),
                    last.holdings.len()
                );
            }
            None => {
                let _ = writeln!(out, "{}. {}\n   まだ記録がありません", i + 1, row.label());
            }
        }
    }

    fn today<'r>(row: &'r Row, day: &str) -> Option<&'r JournalEntry> {
        row.last().filter(|e| e.day == day)
    }
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for row in &rows {
        if let Some(e) = today(row, &day_text) {
            ids.extend(e.fills.iter().map(|f| f.instrument_id.as_str()));
            ids.extend(e.next_orders.iter().map(|o| o.instrument_id.as_str()));
        }
    }
    let names = names(view, &ids, day);
    let instrument = |id: &str| match names.get(id) {
        Some(name) => format!("{} {name}", id.trim_start_matches("JP_")),
        None => id.trim_start_matches("JP_").to_owned(),
    };

    let _ = writeln!(out, "\n■ 今日の約定");
    let mut any = false;
    for row in &rows {
        let Some(e) = today(row, &day_text).filter(|e| !e.fills.is_empty()) else {
            continue;
        };
        any = true;
        let fills: Vec<String> = e
            .fills
            .iter()
            .map(|f| {
                let side = if f.quantity < 0 { "売" } else { "買" };
                format!(
                    "{side} {} {}株",
                    instrument(&f.instrument_id),
                    f.quantity.abs()
                )
            })
            .collect();
        let _ = writeln!(
            out,
            "{}: {}",
            row.operation.definition.operation_id,
            fills.join(" / ")
        );
    }
    if !any {
        let _ = writeln!(out, "なし");
    }

    let _ = writeln!(out, "\n■ 明日の注文（株数は推定）");
    let mut any = false;
    for row in &rows {
        let Some(e) = today(row, &day_text).filter(|e| !e.next_orders.is_empty()) else {
            continue;
        };
        any = true;
        let orders: Vec<String> = e
            .next_orders
            .iter()
            .map(|o| {
                let side = if o.direction == "SELL" { "売" } else { "買" };
                let shares = o
                    .estimated_quantity
                    .map_or_else(|| "株数未定".to_owned(), |q| format!("{q}株"));
                format!("{side} {} {shares}", instrument(&o.instrument_id))
            })
            .collect();
        let _ = writeln!(
            out,
            "{}: {}",
            row.operation.definition.operation_id,
            orders.join(" / ")
        );
    }
    if !any {
        let _ = writeln!(out, "なし");
    }

    let _ = writeln!(out, "\n■ 注意");
    let notes = notes(&store, &rows, &day_text);
    if notes.is_empty() {
        let _ = writeln!(out, "なし");
    }
    for note in notes {
        let _ = writeln!(out, "{note}");
    }
    Ok(out.trim_end().to_owned())
}

/// The line of D's benchmarks: the market and the Settings' budget, equal weight.
fn benchmarks(data_root: &Path, view: &mut View, day: Date) -> String {
    let settings = setup::settings(data_root)
        .ok()
        .flatten()
        .map(|s| qrp_dsl::Settings {
            target_gross_budget_jpy: s.target_gross_budget_jpy,
            minimum_purchasable_lots: s.minimum_purchasable_lots,
        });
    let (market, budget) =
        match benchmark::levels(view, settings.as_ref(), qrp_dsl::Restriction::ALL) {
            Ok(levels) => match levels.dates.iter().position(|d| *d == day) {
                Some(t) if t > 0 => (
                    levels.ret(Benchmark::Market, t - 1, 1),
                    levels.ret(Benchmark::Budget, t - 1, 1),
                ),
                _ => (f64::NAN, f64::NAN),
            },
            Err(error) => {
                eprintln!(
                    "{}",
                    json!({"event": "report", "benchmarks": error.to_string()})
                );
                (f64::NAN, f64::NAN)
            }
        };
    format!(
        "市場 {}  予算内 {}（等加重の前日比）",
        percent(market),
        percent(budget)
    )
}

/// What needs a look: the stop of an advance and the days without BUYs (as the operation's
/// notice tells them), a restated last line, an operation not at D, a holding without D's
/// price.
fn notes(store: &OperationStore, rows: &[Row], day: &str) -> Vec<String> {
    let mut notes = Vec::new();
    for row in rows {
        let id = &row.operation.definition.operation_id;
        if let Ok(Some(notice)) = operation_notice(store, id) {
            if let Some(stop) = &notice.stop {
                notes.push(format!(
                    "{id}: 前進が止まっています（{}）{} {}（{}）。直前の記録は {}。確かめること: {}",
                    stop.day.as_deref().unwrap_or("日の特定なし"),
                    if stop.in_decision { "判断の途中" } else { "判断の外" },
                    stop.code,
                    stop.message,
                    stop.last_success_day.as_deref().unwrap_or("なし"),
                    stop.next_check
                ));
            }
            if let (Some(first), Some(last)) = (notice.degraded.first(), notice.degraded.last()) {
                notes.push(format!(
                    "{id}: 買いを出さずに進めた日が {} 日あります（{} 〜 {}、最後の原因 {}）",
                    notice.degraded.len(),
                    first.day,
                    last.day,
                    last.code
                ));
            }
        }
        let Some(last) = row.last() else {
            notes.push(format!(
                "{id}: まだ記録がありません（開始日待ちか、前進の失敗）"
            ));
            continue;
        };
        if last.day.as_str() != day {
            notes.push(format!("{id}: 記録が {} で止まっています", last.day));
        }
        if let Some(restated) = &store.restated_now(id) {
            notes.push(format!(
                "{id}: {} の記録と、今回の流し直しの結果が違います",
                restated.day
            ));
        }
        let held: BTreeSet<&str> = last
            .holdings
            .iter()
            .map(|h| h.instrument_id.as_str())
            .collect();
        let unquoted = PreviewArea::open(&store.area(id))
            .ok()
            .and_then(|area| area.summary().ok())
            .map(|summary| {
                summary
                    .unquoted_holdings
                    .iter()
                    .filter(|u| held.contains(u.instrument_id.as_str()))
                    .map(|u| {
                        let code = u.instrument_id.trim_start_matches("JP_");
                        match (u.unresolved, u.cause.as_str()) {
                            (true, "DELISTED") => {
                                format!("{code}（上場廃止後・未解消。換金額は不明）")
                            }
                            (true, _) => format!("{code}（未解消）"),
                            _ => code.to_owned(),
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !unquoted.is_empty() {
            notes.push(format!("{id}: 価格の途切れた保有 {}", unquoted.join("・")));
        }
    }
    notes
}

/// The newest kept report.
fn latest(data_root: &Path) -> Result<Option<Report>> {
    let dir = dir(data_root);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Io(format!("read {}", dir.display()), e)),
    };
    let newest = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.strip_suffix(".json")
                .is_some_and(|day| Date::parse(day).is_some())
        })
        .max();
    match newest {
        Some(name) => setup::read_json(&dir.join(name)),
        None => Ok(None),
    }
}

/// `GET /api/reports/latest`.
pub fn route(data_root: &Path, method: &str, rest: &[&str]) -> Option<Result<Response, Response>> {
    Some(match (method, rest) {
        ("GET", ["latest"]) => match latest(data_root) {
            Ok(report) => Ok(Response::json(200, &json!({ "report": report }))),
            Err(error) => {
                eprintln!("qrp service: reports: {error}");
                Err(Response::error(
                    500,
                    "INTERNAL",
                    "the Service failed; see logs/service.log",
                ))
            }
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_in_the_sample() {
        assert_eq!(percent(-0.007363), "−0.74%");
        assert_eq!(percent(0.0123), "+1.23%");
        assert_eq!(percent(-0.00001), "+0.00%");
        assert_eq!(percent(f64::NAN), "—");
        assert_eq!(yen(992_637.4), "992,637");
        assert_eq!(yen(99_802.0), "99,802");
        assert_eq!(yen(1_000.0), "1,000");
        assert_eq!(yen(-1_234.0), "−1,234");
        assert_eq!(capital(1_000_000.0), "100万");
        assert_eq!(capital(123_456.0), "123,456");
    }

    #[test]
    fn weekdays_are_japanese() {
        assert_eq!(weekday(Date::parse("2026-10-27").unwrap()), "火");
        assert_eq!(weekday(Date::parse("2026-11-01").unwrap()), "日");
    }
}
