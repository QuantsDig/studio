//! The price-side relations written out as NDJSON for the external cross-check
//! (docs/spec/cross-check.md §2): `daily_market`, `daily_adjustment`, `calendar` and
//! `classification`, with `delisting_notices` and `supervision_events` when the Data Plane
//! has them. One JSON object per line, in the relation's column names; the rows are only
//! written out (the checker does the adjusting and the missing-value rules itself).
//!
//! It reads a published view and writes under the directory it is given, one row at a
//! time (the memory does not grow with the rows). The files are a copy of the J-Quants data:
//! see [`NOTICE`].

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use serde_json::{Value, json};

use crate::date::Date;
use crate::relation::{
    BarColumns, CalendarColumns, ClassificationColumns, DelistingColumns, FactorColumns,
    SupervisionColumns,
};
use crate::store::{Selection, View};

/// The first line of the `README.txt` written beside the files.
pub const NOTICE: &str = "これは J-Quants のデータの複製です。私的利用に限り、配布・共有・リポジトリやクラウドへの保存をしないでください。J-Quants を解約したら削除してください。";

/// The rows written per relation.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ExportCounts {
    pub daily_market: u64,
    pub daily_adjustment: u64,
    pub calendar: u64,
    pub classification: u64,
    pub delisting_notices: u64,
    pub supervision_events: u64,
}

/// Writes the relations through `to` (every row from the start of the Data Plane: the
/// checker needs the history before its period) of `instrument_ids` (`None`: every
/// instrument) into `dir`. `dir` must be empty or not exist; nothing existing is overwritten.
pub fn export_cross_check(
    view: &View,
    instrument_ids: Option<&[&str]>,
    to: Date,
    dir: &Path,
) -> io::Result<ExportCounts> {
    if dir.exists() && fs::read_dir(dir)?.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} is not empty", dir.display()),
        ));
    }
    fs::create_dir_all(dir)?;
    let from = Date::parse("1900-01-01").expect("a date");
    let all: Vec<&str>;
    let ids: &[&str] = match instrument_ids {
        Some(ids) => ids,
        None => {
            all = view.instrument_ids().collect();
            &all
        }
    };
    let writer = |name: &str| File::create(dir.join(name)).map(BufWriter::new);
    let mut counts = ExportCounts::default();

    let mut out = writer("daily_market.ndjson")?;
    let selection = view.daily_market(ids, from, to);
    counts.daily_market = rows(&selection, ids, &mut out, |chunk, id, i| {
        let bars = BarColumns::new(chunk);
        json!({
            "instrument_id": id,
            "session_date": Date(bars.session_dates[i]).to_string(),
            "open": bars.open[i], "high": bars.high[i], "low": bars.low[i], "close": bars.close[i],
            "volume": bars.volume.get(i), "turnover": bars.turnover.get(i),
        })
    })?;
    out.flush()?;

    let mut out = writer("daily_adjustment.ndjson")?;
    let selection = view.daily_adjustment(ids, from, to);
    counts.daily_adjustment = rows(&selection, ids, &mut out, |chunk, id, i| {
        let factors = FactorColumns::new(chunk);
        json!({
            "instrument_id": id,
            "session_date": Date(factors.session_dates[i]).to_string(),
            "adjustment_factor": factors.adjustment_factor.get(i),
        })
    })?;
    out.flush()?;

    let mut out = writer("calendar.ndjson")?;
    for chunk in view.calendar(from, to) {
        let calendar = CalendarColumns::new(&chunk);
        for i in 0..chunk.len() {
            line(
                &mut out,
                &json!({
                    "session_date": Date(calendar.session_dates[i]).to_string(),
                    "division": calendar.division[i],
                }),
            )?;
            counts.calendar += 1;
        }
    }
    out.flush()?;

    let mut out = writer("classification.ndjson")?;
    let selection = view.classification(ids, from, to);
    counts.classification = rows(&selection, ids, &mut out, |chunk, id, i| {
        let c = ClassificationColumns::new(chunk);
        json!({
            "instrument_id": id,
            "code": c.code.get(i),
            "effective_from": Date(c.effective_from[i]).to_string(),
            "name": c.name.get(i),
            "sector33_code": c.sector33_code.get(i),
            "sector33_name": c.sector33_name.get(i),
            "market_code": c.market_code.get(i),
            "product_category": c.product_category.get(i),
            "scale_category": c.scale_category.get(i),
            "margin_code": c.margin_code.get(i),
        })
    })?;
    out.flush()?;

    let day = |d: i32| Date(d).to_string();
    let mut out = writer("delisting_notices.ndjson")?;
    let selection = view.delisting_notices(ids, from, to);
    counts.delisting_notices = rows(&selection, ids, &mut out, |chunk, id, i| {
        let n = DelistingColumns::new(chunk);
        json!({
            "instrument_id": id,
            "usable_from": day(n.usable_from[i]),
            "delisting_date": n.delisting_date(i).map(day),
            "announced_on": n.announced_on(i).map(day),
            "announced_precision": n.announced_precision[i],
            "source": n.source[i],
            "status": n.status[i],
            "reason": n.reason.get(i),
        })
    })?;
    out.flush()?;

    let mut out = writer("supervision_events.ndjson")?;
    let selection = view.supervision_events(ids, from, to);
    counts.supervision_events = rows(&selection, ids, &mut out, |chunk, id, i| {
        let e = SupervisionColumns::new(chunk);
        json!({
            "instrument_id": id,
            "usable_from": day(e.usable_from[i]),
            "event_date": day(e.event_date(i)),
            "event": e.event[i],
            "source": e.source[i],
            "status": e.status[i],
        })
    })?;
    out.flush()?;

    let mut readme = writer("README.txt")?;
    writeln!(readme, "{NOTICE}")?;
    writeln!(
        readme,
        "relations: daily_market, daily_adjustment, calendar, classification, delisting_notices, supervision_events (docs/spec/cross-check.md 2章). Rows through {to}."
    )?;
    readme.flush()?;
    Ok(counts)
}

/// Writes every row of the requested instruments, instrument by instrument.
fn rows(
    selection: &Selection<'_>,
    ids: &[&str],
    out: &mut impl Write,
    mut row: impl FnMut(&crate::relation::Chunk<'_>, &str, usize) -> Value,
) -> io::Result<u64> {
    let mut count = 0;
    for (k, id) in ids.iter().enumerate().take(selection.len()) {
        for chunk in selection.chunks(k) {
            for i in 0..chunk.len() {
                line(out, &row(&chunk, id, i))?;
                count += 1;
            }
        }
    }
    Ok(count)
}

fn line(out: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")
}
