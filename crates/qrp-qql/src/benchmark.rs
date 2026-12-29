//! The benchmarks (docs/spec/qql.md §2.1): four daily cumulative indices that a search's
//! measures compare with, kept in the derived store under `<derived>/benchmarks/`: the
//! universe's two in `market.bin`, whatever the Settings, and the budget's two per price
//! cap in `budget-<num>-<den>.bin` (the cap `budget / (100 × lots)` as a reduced
//! fraction, so Settings with the same cap share it). The daily batch appends the fetched
//! days ([`update`]); a search reads the files and computes in memory only the days they
//! lack ([`levels`]), with the same function, so the values are the same with or without
//! them.
//!
//! On session `d` with previous session `p`, the members are the instruments in the
//! universe on `p` (the budget's members are those of them that are candidates on `p` under
//! the Settings, [`candidate_reason`]). A member's return is `pct_change(s.adj_close, 1)`
//! on `d` (from its previous observation, skipping missing days) and its weight its
//! `s.market_cap` on `p`. The equal-weight return is the mean of the members' known
//! returns, the cap-weight return `Σ w·r / Σ w` over the members with a known return and a
//! positive weight, and either is 0 without such members. The level is the product of
//! `1 + return` from the calendar's second session, whose level is 1 (the first session's
//! return has no previous session to read).
//!
//! Beside each level the files keep the day's overnight return, the same members' return
//! from the previous session's close to the day's open (`adj_open / lag(adj_close, 1) − 1`,
//! averaged with the same weights over the members whose open is known as well), so that a
//! return can start at the open of a session instead of the close before it ([`Levels::ret_open`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use qrp_data::{Date, View};
use qrp_dsl::{Mode, Program, QualificationReason, Restriction, Settings, candidate_reason};
use serde::{Deserialize, Serialize};

use crate::QqlError;
use crate::query::{DEFAULT_INPUTS, Root};
use crate::run::{Day, calendar_sessions, scaled_budget, stream};

/// The benchmarks, in the order of [`Levels::series`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Benchmark {
    /// `mkt_return(h)`: the universe, equal weight.
    Market,
    /// `mkt_capw_return(h)`: the universe, weighted by the previous day's market cap (in
    /// place of TOPIX).
    MarketCapw,
    /// `budget_return(h)`: the Settings' candidates, equal weight.
    Budget,
    /// `budget_capw_return(h)`: the Settings' candidates, weighted by market cap.
    BudgetCapw,
}

impl Benchmark {
    fn index(self) -> usize {
        self as usize
    }

    /// Whether the series needs the Settings.
    pub fn needs_settings(self) -> bool {
        matches!(self, Benchmark::Budget | Benchmark::BudgetCapw)
    }
}

/// The benchmarks' levels on every session of the calendar (NaN before the second session,
/// and for the budget's two without Settings).
#[derive(Clone, PartialEq, Debug)]
pub struct Levels {
    pub dates: Vec<Date>,
    pub series: [Vec<f64>; 4],
    /// Per benchmark, the overnight return of each session (from the previous session's close
    /// to its open; NaN where the level is NaN).
    pub overnight: [Vec<f64>; 4],
}

impl Levels {
    /// The return of `benchmark` from the close of session `t` to the close of `t + h`.
    pub fn ret(&self, benchmark: Benchmark, t: usize, h: usize) -> f64 {
        let series = &self.series[benchmark.index()];
        match (series.get(t), series.get(t + h)) {
            (Some(a), Some(b)) => {
                let r = b / a - 1.0;
                if r.is_finite() { r } else { f64::NAN }
            }
            _ => f64::NAN,
        }
    }

    /// The return of `benchmark` from the open of session `t + 1` to the close of `t + h`:
    /// the return from the close of `t` with the overnight return of session `t + 1` taken out
    /// (`(1 + ret) / (1 + overnight) − 1`), so that it starts where `fwd_return(h)` of an
    /// instrument does. NaN when `h` is 0 (no span), or when `t + 1` has no overnight return
    /// (the first two sessions).
    pub fn ret_open(&self, benchmark: Benchmark, t: usize, h: usize) -> f64 {
        // From the open of `t + 1` to the close of `t` is no span at all (not the overnight of
        // a session outside it, which the formula below would leave).
        if h == 0 {
            return f64::NAN;
        }
        let ret = self.ret(benchmark, t, h);
        let r = (1.0 + ret)
            / (1.0
                + self.overnight[benchmark.index()]
                    .get(t + 1)
                    .copied()
                    .unwrap_or(f64::NAN))
            - 1.0;
        if r.is_finite() { r } else { f64::NAN }
    }
}

/// The version of the computation; a change makes every stored file stale.
const TAG: &str = "benchmarks-4";
const MAGIC: &[u8; 8] = b"QRPBNCH3";
const DIR: &str = "benchmarks";
const MARKET: &str = "market";

/// How long a budget file no Settings use is kept after it was last written (the derived
/// store's grace, [`qrp_dsl::derived::GRACE_SECS`]).
const GRACE: Duration = Duration::from_secs(qrp_dsl::derived::GRACE_SECS);

/// The budget's price cap `budget / (100 × lots)` as a reduced fraction.
fn cap(settings: &Settings) -> (u64, u64) {
    fn gcd(a: u64, b: u64) -> u64 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let (num, den) = (
        settings.target_gross_budget_jpy,
        qrp_dsl::UNIT * settings.minimum_purchasable_lots,
    );
    let g = gcd(num, den).max(1);
    (num / g, den / g)
}

/// One file: the universe's two series, or the budget's two under one price cap.
#[derive(Clone, Copy)]
struct Part {
    budget: Option<Settings>,
    /// What the universe is restricted to ([`Restriction::ALL`]: nothing).
    restriction: Restriction,
}

/// The most named instruments a benchmark's name writes out.
const NAMED_IN_FULL: usize = 8;

impl Part {
    fn name(&self) -> String {
        let base = match &self.budget {
            None => MARKET.to_owned(),
            Some(settings) => {
                let (num, den) = cap(settings);
                format!("budget-{num}-{den}")
            }
        };
        // A restricted universe is another index: `market@111-112`, `budget-1-2@113`, and with
        // a price band `market@111@500-5000`, `market@p500-` (an open side is left empty).
        let mut name = base;
        // Named instruments: the codes themselves while they are few (`market@i1357-1570`),
        // else their count and the SHA-256 of the canonical text (the name is a file name).
        if let Some(codes) = self.restriction.codes.text() {
            let count = self.restriction.codes.codes().count();
            name = if count <= NAMED_IN_FULL {
                format!("{name}@i{}", codes.replace(',', "-"))
            } else {
                use sha2::{Digest, Sha256};
                let digest: String = Sha256::digest(codes.as_bytes())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                format!("{name}@i{count}x{digest}")
            };
        }
        if let Some(codes) = self.restriction.markets.text() {
            name = format!("{name}@{}", codes.replace(',', "-"));
        }
        if let Some(codes) = self.restriction.sectors.text() {
            name = format!("{name}@s{}", codes.replace(',', "-"));
        }
        if let Some(words) = self.restriction.scales.text() {
            name = format!("{name}@c{}", words.replace(',', "-"));
        }
        if let Some(band) = self.restriction.band.text() {
            name = format!("{name}@p{}", band.replace("..", "-"));
        }
        name
    }

    /// The part's series among [`Levels::series`].
    fn first_series(&self) -> usize {
        if self.budget.is_some() { 2 } else { 0 }
    }
}

fn parts(settings: Option<&Settings>, restriction: Restriction) -> Vec<Part> {
    std::iter::once(Part {
        budget: None,
        restriction,
    })
    .chain(settings.map(|s| Part {
        budget: Some(*s),
        restriction,
    }))
    .collect()
}

/// The input declaration of the benchmarks' (and every QQL query's) primary input, with the
/// restriction of `restriction` (`markets`, `price`).
pub fn inputs(restriction: Restriction) -> String {
    match restriction.text() {
        None => DEFAULT_INPUTS.to_owned(),
        Some(clauses) => format!("{DEFAULT_INPUTS} {clauses}"),
    }
}

/// What a stored file was computed from; a file is used only when all of it but the view
/// (the rewrites since it decide) matches.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Header {
    tag: String,
    code: String,
    data_format: u32,
    lineage: String,
    view: u64,
    first_day: Date,
    part: String,
}

/// One part's series: the two levels (equal weight, cap weight), then the two overnight
/// returns.
#[derive(Clone, Default)]
struct Series {
    dates: Vec<Date>,
    values: [Vec<f64>; 4],
}

fn path(root: &Path, part: &Part) -> PathBuf {
    root.join(DIR).join(format!("{}.bin", part.name()))
}

fn header(view: &View, calendar: &[Date], part: &Part) -> Option<Header> {
    Some(Header {
        tag: TAG.to_owned(),
        code: qrp_dsl::derived::code_tag().to_owned(),
        data_format: view.format(),
        lineage: view.lineage()?.to_owned(),
        view: view.number(),
        first_day: *calendar.first()?,
        part: part.name(),
    })
}

fn encode(header: &Header, series: &Series) -> Vec<u8> {
    let text = serde_json::to_vec(header).expect("a header serializes");
    let mut out = Vec::with_capacity(16 + text.len() + series.dates.len() * 20);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&text);
    out.extend_from_slice(&(series.dates.len() as u32).to_le_bytes());
    for (t, date) in series.dates.iter().enumerate() {
        out.extend_from_slice(&date.0.to_le_bytes());
        for values in &series.values {
            out.extend_from_slice(&values[t].to_le_bytes());
        }
    }
    out
}

fn decode(bytes: &[u8]) -> Option<(Header, Series)> {
    let mut at = 0;
    let mut take = |n: usize| -> Option<&[u8]> {
        let part = bytes.get(at..at + n)?;
        at += n;
        Some(part)
    };
    if take(8)? != MAGIC {
        return None;
    }
    let len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    let header: Header = serde_json::from_slice(take(len)?).ok()?;
    let days = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    let mut series = Series::default();
    for _ in 0..days {
        series
            .dates
            .push(Date(i32::from_le_bytes(take(4)?.try_into().ok()?)));
        for values in &mut series.values {
            values.push(f64::from_le_bytes(take(8)?.try_into().ok()?));
        }
    }
    (at == bytes.len()).then_some((header, series))
}

/// The leading days of a stored file that are still right for `view`: none unless it was
/// computed from the same code and Data Plane, and only the days before the earliest day a
/// later publish rewrote.
fn kept(root: Option<&Path>, part: &Part, view: &View, calendar: &[Date]) -> Series {
    let stored = root
        .and_then(|root| fs::read(path(root, part)).ok())
        .and_then(|bytes| decode(&bytes));
    let (Some(now), Some((header, mut series))) = (header(view, calendar, part), stored) else {
        return Series::default();
    };
    let same = Header {
        view: now.view,
        ..header.clone()
    };
    if same != now || header.view > now.view {
        return Series::default();
    }
    let Some(rewritten) = view.rewritten_since(header.view) else {
        return Series::default();
    };
    let mut keep = series
        .dates
        .iter()
        .zip(calendar)
        .take_while(|(a, b)| a == b && rewritten.is_none_or(|day| **a < day))
        .count();
    // Resuming reads the last kept day again as the previous session.
    if keep < 2 {
        keep = 0;
    }
    series.dates.truncate(keep);
    for values in &mut series.values {
        values.truncate(keep);
    }
    series
}

/// The four roots: the return, the weight, the unadjusted close (for the budget) and the
/// overnight return.
fn roots(restriction: Restriction) -> Vec<Root> {
    [
        "pct_change(s.adj_close, 1)",
        "s.market_cap",
        "s.close",
        "s.adj_open / lag(s.adj_close, 1) - 1",
    ]
    .iter()
    .map(|text| Root {
        program: Program::compile_shared(
            &format!("{}\n{text}", inputs(restriction)),
            Mode::Feature,
            &[],
        )
        .expect("the benchmarks' expressions check"),
        primary_admission: false,
        instrument: true,
    })
    .collect()
}

/// Every part's series extended to the calendar's last session, in one evaluation from
/// the earliest day one of them lacks.
fn extend(
    view: &mut View,
    calendar: &[Date],
    parts: &[Part],
    series: &mut [Series],
    restriction: Restriction,
) -> Result<(), QqlError> {
    if calendar.len() < 2 {
        return Ok(());
    }
    for s in series.iter_mut().filter(|s| s.dates.is_empty()) {
        // Session 0 has no level; session 1 is the base.
        s.dates.extend_from_slice(&calendar[..2]);
        for (k, values) in s.values.iter_mut().enumerate() {
            // The levels start at 1 on session 1; an overnight return needs a level before.
            values.extend([f64::NAN, if k < 2 { 1.0 } else { f64::NAN }]);
        }
    }
    let from = series.iter().map(|s| s.dates.len()).min().unwrap_or(0) - 1;
    if from + 1 == calendar.len() {
        return Ok(());
    }
    let roots = roots(restriction);
    let scaled = scaled_budget(view.window_bytes(), roots.len());
    let mut previous: Option<Day> = None;
    let result = qrp_data::with_window_bytes(scaled, || {
        stream(
            view,
            &roots,
            None,
            calendar[from],
            calendar[calendar.len() - 1],
            |day| {
                if let Some(p) = &previous {
                    for (part, s) in parts.iter().zip(series.iter_mut()) {
                        if s.dates.last() != Some(&p.date) {
                            continue;
                        }
                        let returns = returns(p, &day, part.budget.as_ref());
                        s.dates.push(day.date);
                        for (k, (values, r)) in s.values.iter_mut().zip(returns).enumerate() {
                            if k < 2 {
                                let last = *values.last().expect("a level before");
                                values.push(last * (1.0 + r));
                            } else {
                                values.push(r);
                            }
                        }
                    }
                }
                previous = Some(day);
                Ok(())
            },
        )
    });
    result?;
    if series.iter().any(|s| s.dates.as_slice() != calendar) {
        return Err(QqlError::new(
            "QQL_INTERNAL",
            "the benchmarks did not reach the calendar's last session",
        ));
    }
    Ok(())
}

/// The equal-weight and cap-weight returns of day `d` from its previous session `p`, over
/// the universe's members (`budget` `None`) or the budget's, then the same two overnight
/// returns (over the members whose open is known too; 0 without such members).
fn returns(p: &Day, d: &Day, budget: Option<&Settings>) -> [f64; 4] {
    let (r, weight, close, overnight) = (&d.values[0], &p.values[1], &p.values[2], &d.values[3]);
    // Sum of r, count, sum of w·r, sum of w; then the same of the overnight returns.
    let mut sum = [0.0f64; 8];
    for i in 0..r.len() {
        if p.universe[i] != QualificationReason::Qualified || !r[i].is_finite() {
            continue;
        }
        if let Some(settings) = budget {
            let close = close[i].is_finite().then_some(close[i]);
            if candidate_reason(p.universe[i], p.date, close, settings, qrp_dsl::UNIT)
                != QualificationReason::Qualified
            {
                continue;
            }
        }
        let w = weight[i];
        let weighted = w.is_finite() && w > 0.0;
        sum[0] += r[i];
        sum[1] += 1.0;
        if weighted {
            sum[2] += w * r[i];
            sum[3] += w;
        }
        if overnight[i].is_finite() {
            sum[4] += overnight[i];
            sum[5] += 1.0;
            if weighted {
                sum[6] += w * overnight[i];
                sum[7] += w;
            }
        }
    }
    let ratio = |a: f64, b: f64| if b > 0.0 { a / b } else { 0.0 };
    [
        ratio(sum[0], sum[1]),
        ratio(sum[2], sum[3]),
        ratio(sum[4], sum[5]),
        ratio(sum[6], sum[7]),
    ]
}

fn assemble(calendar: &[Date], parts: &[Part], series: Vec<Series>) -> Levels {
    let mut levels = Levels {
        dates: calendar.to_vec(),
        series: std::array::from_fn(|_| vec![f64::NAN; calendar.len()]),
        overnight: std::array::from_fn(|_| vec![f64::NAN; calendar.len()]),
    };
    for (part, s) in parts.iter().zip(series) {
        for (k, values) in s.values.into_iter().enumerate() {
            if k < 2 {
                levels.series[part.first_series() + k] = values;
            } else {
                levels.overnight[part.first_series() + k - 2] = values;
            }
        }
    }
    levels
}

/// The benchmarks' levels for `view` and `settings`: the derived store's files, extended
/// in memory to the last session when they lack days (nothing is written).
pub fn levels(
    view: &mut View,
    settings: Option<&Settings>,
    restriction: Restriction,
) -> Result<Levels, QqlError> {
    let calendar = calendar_sessions(view);
    let parts = parts(settings, restriction);
    let mut series: Vec<Series> = parts
        .iter()
        .map(|part| kept(view.derived_root(), part, view, &calendar))
        .collect();
    extend(view, &calendar, &parts, &mut series, restriction)?;
    Ok(assemble(&calendar, &parts, series))
}

/// What [`update`] did to one file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PartReport {
    /// `market` or `budget-<num>-<den>`.
    pub name: String,
    /// `BUILT` (from the first session), `APPENDED` or `UP_TO_DATE`.
    pub outcome: &'static str,
    /// The sessions computed.
    pub computed: usize,
}

/// What [`update`] did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Report {
    pub parts: Vec<PartReport>,
    pub through: Option<Date>,
    /// The budget files of other price caps removed (unused for [`GRACE`]).
    pub removed: Vec<String>,
}

/// Brings the derived store's benchmarks up to `view`'s last session under `settings`
/// (the daily batch and `qrp build-derived-store`): only the sessions the files lack are
/// computed, each file is replaced atomically, and the budget files of other price caps
/// are removed once unwritten for [`GRACE`].
pub fn update(view: &mut View, settings: Option<&Settings>) -> Result<Report, QqlError> {
    let io =
        |what: String| move |e: io::Error| QqlError::new("QQL_INTERNAL", format!("{what}: {e}"));
    let root = view
        .derived_root()
        .ok_or_else(|| QqlError::new("QQL_INTERNAL", "the view has no derived store"))?
        .to_owned();
    let calendar = calendar_sessions(view);
    let parts = parts(settings, Restriction::ALL);
    let mut series: Vec<Series> = parts
        .iter()
        .map(|part| kept(Some(&root), part, view, &calendar))
        .collect();
    let starts: Vec<usize> = series.iter().map(|s| s.dates.len()).collect();
    extend(view, &calendar, &parts, &mut series, Restriction::ALL)?;
    let dir = root.join(DIR);
    fs::create_dir_all(&dir).map_err(io("create the benchmarks' directory".into()))?;
    let mut reports = Vec::new();
    for ((part, s), start) in parts.iter().zip(&series).zip(starts) {
        let computed = s.dates.len() - start;
        let outcome = match (start, computed) {
            (_, 0) => "UP_TO_DATE",
            (0, _) => "BUILT",
            _ => "APPENDED",
        };
        if computed > 0
            && let Some(header) = header(view, &calendar, part)
        {
            let target = path(&root, part);
            let temporary = dir.join(format!("{}.{}.tmp", part.name(), std::process::id()));
            fs::write(&temporary, encode(&header, s))
                .map_err(io(format!("write {}", temporary.display())))?;
            fs::rename(&temporary, &target).map_err(io(format!("replace {}", target.display())))?;
        }
        reports.push(PartReport {
            name: part.name(),
            outcome,
            computed,
        });
    }
    let live: Vec<String> = parts.iter().map(|p| format!("{}.bin", p.name())).collect();
    let mut removed = Vec::new();
    for entry in fs::read_dir(&dir).map_err(io(format!("read {}", dir.display())))? {
        let entry = entry.map_err(io(format!("read {}", dir.display())))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if live.contains(&name) || !name.starts_with("budget-") {
            continue;
        }
        let idle = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok());
        if idle.is_none_or(|idle| idle >= GRACE) {
            fs::remove_file(entry.path()).map_err(io(format!("remove {name}")))?;
            removed.push(name);
        }
    }
    Ok(Report {
        parts: reports,
        through: calendar.last().copied(),
        removed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_round_trip() {
        let series = Series {
            dates: vec![Date(10), Date(11)],
            values: [
                vec![f64::NAN, 1.0],
                vec![f64::NAN, 2.5],
                vec![f64::NAN, f64::NAN],
                vec![f64::NAN, 0.001],
            ],
        };
        let header = Header {
            tag: TAG.into(),
            code: "c".into(),
            data_format: 1,
            lineage: "l".into(),
            view: 3,
            first_day: Date(10),
            part: "budget-2000-1".into(),
        };
        let (h, s) = decode(&encode(&header, &series)).unwrap();
        assert_eq!(h, header);
        assert_eq!(s.dates, series.dates);
        for (a, b) in s.values.iter().zip(&series.values) {
            let bits = |v: &Vec<f64>| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(a), bits(b));
        }
        assert!(decode(&encode(&header, &series)[..20]).is_none());
    }

    #[test]
    fn settings_with_the_same_cap_share_a_file() {
        let name = |budget, lots| {
            Part {
                budget: Some(Settings {
                    target_gross_budget_jpy: budget,
                    minimum_purchasable_lots: lots,
                }),
                restriction: Restriction::ALL,
            }
            .name()
        };
        assert_eq!(name(1_000_000, 5), "budget-2000-1");
        assert_eq!(name(400_000, 2), "budget-2000-1");
        assert_eq!(name(1_000_000, 3), "budget-10000-3");
        assert_eq!(
            Part {
                budget: None,
                restriction: Restriction::ALL
            }
            .name(),
            "market"
        );
        let restricted = |codes: &[u32], budget| Part {
            budget,
            restriction: Restriction {
                markets: qrp_dsl::MarketSet::from_codes(codes).unwrap(),
                ..Restriction::ALL
            },
        };
        assert_eq!(restricted(&[111, 112], None).name(), "market@111-112");
        assert_eq!(restricted(&[113], None).name(), "market@113");
        let named = |codes: &[&str]| Part {
            budget: None,
            restriction: Restriction {
                codes: qrp_dsl::CodeSet::from_codes(codes).unwrap(),
                ..Restriction::ALL
            },
        };
        assert_eq!(named(&["1570", "1357"]).name(), "market@i1357-1570");
        let many: Vec<String> = (1000..1009).map(|code| code.to_string()).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let name = named(&many).name();
        assert!(name.starts_with("market@i9x") && name.len() == "market@i9x".len() + 64);
        // All three codes are no restriction.
        assert_eq!(restricted(&[113, 111, 112], None).name(), "market");
    }
}
