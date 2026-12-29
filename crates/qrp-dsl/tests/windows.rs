//! Evaluation window by window (docs/spec/dsl.md): whatever the window budget, so however
//! many calendar months one window holds, every output is bit for bit the one a single
//! window over the whole period gives. The states carried across window boundaries (history
//! tails, prefix states, cumulative adjustment factors, group keys, classification) are
//! exercised by rows that change near the boundaries.

mod common;

use common::*;
use qrp_data::{Date, View};
use qrp_dsl::{Request, Targets, evaluate};
use serde_json::json;

const CODES: [&str; 6] = ["13010", "72030", "67580", "99840", "13050", "40050"];

/// Per target: its values (as bits) and reason codes, in day order.
type Lanes = Vec<(String, Vec<Option<u64>>, Vec<Option<&'static str>>)>;

fn lanes(view: &View, source: &str, from: Date, to: Date, targets: Targets) -> Lanes {
    let program = compile(source);
    let request = Request {
        from,
        to,
        targets,
        primary_admission: true,
    };
    let mut out: Lanes = Vec::new();
    evaluate(&program, view, &request, |lane| {
        let k = match out.iter().position(|(t, _, _)| t == lane.target) {
            Some(k) => k,
            None => {
                out.push((lane.target.to_owned(), Vec::new(), Vec::new()));
                out.len() - 1
            }
        };
        let (_, values, reasons) = &mut out[k];
        assert_eq!(values.len(), lane.first_day, "windows in day order");
        values.extend(
            lane.values
                .iter()
                .zip(lane.reasons)
                .map(|(v, r)| r.is_none().then_some(v.to_bits())),
        );
        reasons.extend(lane.reasons.iter().map(|r| r.map(|r| r.code())));
    })
    .unwrap_or_else(|e| panic!("{source}: {e}"));
    out
}

/// Fourteen months of six instruments: gaps, a two-month halt, splits, sector changes, an
/// unclassified stretch and an unknown sector, several of them across month boundaries.
fn world() -> (tempfile::TempDir, View, Vec<Date>) {
    let mut w = World::new("2023-11-01", "2024-12-27");
    let s = w.sessions.clone();
    for (i, code) in CODES.iter().enumerate() {
        let mut product = 1.0;
        for (t, d) in s.iter().enumerate() {
            // Some days have no row (except for the third instrument, so that its prefix
            // functions stay known), and the fifth instrument has a NULL bar now and then.
            if i != 2 && (t * (i + 3)) % 29 == 7 {
                continue;
            }
            // The sixth instrument is halted for two months.
            if i == 5 && *d >= day("2024-03-11") && *d <= day("2024-05-10") {
                continue;
            }
            let close = 100.0 + ((t * 7 + i * 13) % 23) as f64 - (t % 5) as f64 * 0.25;
            // 2:1 splits for the second instrument: on the first session of a month, and
            // in the middle of the one before.
            let factor = if i == 1 && (*d == day("2024-04-01") || *d == day("2024-03-15")) {
                product *= 0.5;
                0.5
            } else {
                1.0
            };
            let close = (i != 4 || t % 37 != 3).then_some(close / product);
            w.bar(code, *d, close, Some(1000.0 + t as f64), Some(factor));
            if i == 2 {
                w.market_cap(code, *d, Some(50_000.0 + t as f64));
            }
            // The first and the fifth instrument miss a market capitalization now and then
            // (no row, or a NULL one), on days with a price row too.
            if (i == 0 || i == 4) && t % 13 != 4 {
                let cap = (t % 17 != 5).then_some(40_000.0 + (t * i) as f64);
                w.market_cap(code, *d, cap);
            }
        }
        for (t, d) in s.iter().enumerate() {
            let s33 = match i {
                // Moves to another sector in the middle of a month.
                0 => Some(if *d < day("2024-05-15") {
                    "0050"
                } else {
                    "3700"
                }),
                // Unclassified until a month boundary.
                3 if *d < day("2024-03-01") => continue,
                // An unknown sector for a few days across a month boundary.
                4 if *d >= day("2024-06-27") && *d <= day("2024-07-03") => None,
                _ => Some(if i % 2 == 0 { "0050" } else { "3700" }),
            };
            // A day here and there without a master row (outside the universe that day).
            if t % 41 == 9 && i == 5 {
                continue;
            }
            // Size categories that change at a month boundary, mid-month, and a stretch
            // without one.
            let scale = match i {
                0 if *d >= day("2024-04-10") && *d <= day("2024-04-25") => Some("TOPIX Mid400"),
                0 => Some("TOPIX Large70"),
                1 if *d < day("2024-07-01") => Some("TOPIX Core30"),
                2 if *d >= day("2024-09-10") && *d <= day("2024-09-20") => None,
                3 if *d >= day("2024-08-14") => Some("TOPIX Core30"),
                _ => Some("TOPIX Mid400"),
            };
            // Margin classifications that change mid-month and across a month boundary.
            let margin = match i {
                0 if *d >= day("2024-05-15") => Some("1"),
                1 if *d >= day("2024-06-28") && *d <= day("2024-07-05") => None,
                2 => Some("3"),
                _ => Some("2"),
            };
            w.classified_row(code, *d, s33, scale, margin);
        }
    }
    // Disclosures: results and forecasts a year apart (so a year-on-year change), one on
    // the last session of a month after the close (in effect from the next month), one on
    // a Saturday, and a forecast revision just before a month boundary.
    let fy = |code: &str, date: &str, time: &str, no: &str, end: &str, next: &str, np: f64| {
        json!({"Code": code, "DiscDate": date, "DiscTime": time, "DiscNo": no,
               "DocType": "FYFinancialStatements_Consolidated_JP", "CurPerType": "FY",
               "CurFYEn": end, "NxtFYEn": next, "Sales": (np * 10.0).to_string(),
               "OP": (np * 2.0).to_string(), "NP": np.to_string(), "EPS": (np / 100.0).to_string(),
               "NxFOP": (np * 2.2).to_string(), "NxFNp": (np * 1.1).to_string()})
    };
    let revision = |code: &str, date: &str, time: &str, no: &str, end: &str, np: f64| {
        json!({"Code": code, "DiscDate": date, "DiscTime": time, "DiscNo": no,
               "DocType": "EarnForecastRevision", "CurFYEn": end,
               "FOP": (np * 2.0).to_string(), "FNP": np.to_string()})
    };
    w.disclosure(fy(
        "72030",
        "2023-11-30",
        "15:00",
        "1",
        "2023-09-30",
        "2024-09-30",
        500.0,
    ));
    w.disclosure(revision(
        "72030",
        "2024-03-29",
        "16:00",
        "2",
        "2024-09-30",
        600.0,
    ));
    w.disclosure(fy(
        "72030",
        "2024-11-29",
        "15:30",
        "3",
        "2024-09-30",
        "2025-09-30",
        650.0,
    ));
    // Short sales by sector: days around the ends of months, for two sectors.
    for (date, restricted) in [
        ("2023-11-30", 30.0),
        ("2024-02-29", 31.0),
        ("2024-03-01", 32.0),
        ("2024-07-31", 33.0),
        ("2024-12-23", 34.0),
    ] {
        for sector in ["0050", "3700"] {
            w.short_ratio(json!({"Date": date, "S33": sector, "SellExShortVa": 100.0,
                "ShrtWithResVa": restricted, "ShrtNoResVa": 5.0}));
        }
    }
    // Margin balances: one published on the last session of a month (read from the next
    // month's first session), one on the first, and weekly ones through a year's end.
    for (code, of, published, long) in [
        ("72030", "2023-11-24", "2023-11-30", 3000.0),
        ("72030", "2024-02-28", "2024-03-01", 3300.0),
        ("72030", "2024-03-27", "2024-03-29", 3600.0),
        ("13010", "2023-11-01", "2023-11-02", 500.0),
        ("13010", "2024-06-28", "2024-07-02", 700.0),
        ("67580", "2024-12-20", "2024-12-24", 900.0),
    ] {
        w.margin(
            json!({"Code": code, "Date": of, "PubDate": published, "IssType": "2",
            "ShrtVol": 100.0, "LongVol": long}),
        );
    }
    // TOPIX every session, and the sector index of 3700 (`0050`) on most.
    for (t, d) in w.sessions.clone().into_iter().enumerate() {
        let close = 2000.0 + t as f64;
        w.topix(json!({"Date": d.to_string(), "O": close - 1.0, "H": close + 2.0, "L": close - 2.0, "C": close}));
        if t % 7 != 3 {
            w.index(json!({"Date": d.to_string(), "Code": "0050", "C": 900.0 + t as f64}));
        }
    }
    // Short positions: two reporters over months and years, one falling below 0.5%.
    for (code, of, published, reporter, ratio) in [
        ("72030", "2023-11-28", "2023-11-30", "A", 0.006),
        ("72030", "2024-02-28", "2024-03-01", "B", 0.011),
        ("72030", "2024-06-26", "2024-06-28", "A", 0.004),
        ("72030", "2024-12-26", "2024-12-30", "B", 0.02),
        ("13010", "2024-03-27", "2024-03-29", "A", 0.0051),
        ("67580", "2025-01-06", "2025-01-08", "B", 0.003),
    ] {
        w.short_position(
            json!({"Code": code, "CalcDate": of, "DiscDate": published, "SSName": reporter,
            "ShrtPosToSO": ratio, "ShrtPosShares": ratio * 1e6}),
        );
    }
    // Daily margin alerts: published on a month's last session, on its first, and a
    // correction of a balance day published later.
    for (code, of, published, long, class) in [
        ("72030", "2023-11-29", "2023-11-30", 3100.0, "002"),
        ("72030", "2024-02-29", "2024-03-01", 3400.0, "003"),
        ("72030", "2024-02-29", "2024-03-04", 3450.0, "003"),
        ("13010", "2024-06-27", "2024-06-28", 800.0, "002"),
        ("67580", "2024-12-27", "2024-12-30", 950.0, "101"),
    ] {
        w.alert(
            json!({"Code": code, "AppDate": of, "PubDate": published,
            "PubReason": {"Restricted": if class == "003" { "1" } else { "0" }, "DailyPublication": "1"},
            "ShrtOut": 100.0, "LongOut": long, "TSEMrgnRegCls": class}),
        );
    }
    // Before the first session: in effect from it.
    w.disclosure(fy(
        "13010",
        "2023-05-12",
        "15:00",
        "0",
        "2023-03-31",
        "2024-03-31",
        100.0,
    ));
    w.disclosure(fy(
        "13010",
        "2024-05-11",
        "",
        "4",
        "2024-03-31",
        "2025-03-31",
        80.0,
    ));
    w.disclosure(revision(
        "13010",
        "2024-08-30",
        "10:00",
        "5",
        "2025-03-31",
        70.0,
    ));
    w.disclosure(fy(
        "67580",
        "2024-01-31",
        "15:00",
        "6",
        "2023-12-31",
        "2024-12-31",
        300.0,
    ));
    w.disclosure(revision(
        "67580",
        "2024-01-31",
        "15:00",
        "7",
        "2024-12-31",
        330.0,
    ));
    // Announced dates, published in one month and read in later windows (a carried row) and
    // one put off, one withdrawn.
    for (code, published, quarter, scheduled) in [
        ("72030", "2024-01-10", "FY", "2024-02-14"),
        ("72030", "2024-02-05", "FY", "2024-02-20"),
        ("67580", "2024-01-12", "FY", "2024-01-30"),
        ("67580", "2024-01-26", "FY", ""),
        ("67580", "2024-02-02", "1Q", "2024-03-01"),
        ("72030", "2024-06-20", "1Q", "2024-08-07"),
    ] {
        w.schedule(
            json!({"Code": code, "PubDate": published, "SchDate": scheduled,
            "FQName": quarter, "FYE": "1231"}),
        );
    }
    let (root, view) = w.open();
    (root, view, s)
}

/// Compares two outputs, naming the first lane and day where they differ.
#[track_caller]
fn assert_same(actual: &Lanes, expected: &Lanes, what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}: lanes");
    for (a, e) in actual.iter().zip(expected) {
        assert_eq!(a.0, e.0, "{what}: lane order");
        assert_eq!(a.1.len(), e.1.len(), "{what}: {} days", a.0);
        for t in 0..a.1.len() {
            assert_eq!(
                (a.1[t].map(f64::from_bits), a.2[t]),
                (e.1[t].map(f64::from_bits), e.2[t]),
                "{what}: {} day {t}",
                a.0
            );
            assert_eq!(a.1[t], e.1[t], "{what}: {} day {t} bits", a.0);
        }
    }
}

fn with_budget(view: &mut View, months: Option<usize>) {
    // A window of `m` months costs this many bytes per month for the six instruments.
    let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
    view.set_window_bytes(months.map_or(usize::MAX / 2, |m| m * per_month));
}

#[test]
fn every_window_budget_gives_the_values_of_one_window() {
    let (_root, mut view, s) = world();
    let ids: Vec<String> = CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect();
    let instruments = Targets::Instruments(ids);
    let groups = Targets::Groups(vec!["0050".into(), "3700".into()]);
    let start = format!("start=\"{}T00:00:00+00:00\"", s[3]);
    let late_start = format!("start=\"{}T00:00:00+00:00\"", day("2024-02-01"));
    let bar = "input primary c: equity_bar\n";
    let sector = "input primary c: equity_bar\ninput s: sector33\n";
    let secondary = "input c: equity_bar\ninput s: sector33\n";
    let cases: Vec<(String, Targets)> = vec![
        (format!("{bar}lag(c.close, 5)"), instruments.clone()),
        (format!("{bar}c.np_yoy"), instruments.clone()),
        (format!("{bar}c.np_vs_forecast"), instruments.clone()),
        (
            format!("{bar}c.f_np_rev + c.f_op / c.op"),
            instruments.clone(),
        ),
        (
            format!("{bar}bars_since(c.disclosed, {start})"),
            instruments.clone(),
        ),
        (format!("{bar}c.earnings_in"), instruments.clone()),
        (
            format!("{bar}c.margin_long / c.margin_short + c.margin_age"),
            instruments.clone(),
        ),
        (
            format!("{bar}c.alert_long / c.alert_short + c.alert_age + c.alert_regulation"),
            instruments.clone(),
        ),
        (
            format!("{bar}c.short_pos_ratio * c.short_pos_holders + c.short_pos_age"),
            instruments.clone(),
        ),
        (
            format!("{bar}c.topix_close / lag(c.topix_open, 1) + c.sector_index_close"),
            instruments.clone(),
        ),
        (
            format!("{bar}c.short_pos_shares / c.volume"),
            instruments.clone(),
        ),
        (
            format!("{bar}c.alert_daily_publication & !c.alert_restricted"),
            instruments.clone(),
        ),
        (
            format!(
                "{bar}c.sector_short_restricted / c.sector_sell_ex_short + c.sector_short_age + c.sector_code"
            ),
            instruments.clone(),
        ),
        (format!("{bar}c.earnings_in <= 7"), instruments.clone()),
        (format!("{bar}difference(c.close, 3)"), instruments.clone()),
        (format!("{bar}pct_change(c.close, 2)"), instruments.clone()),
        (format!("{bar}pct_change(c.adj_close)"), instruments.clone()),
        (
            format!("{bar}c.adj_volume / lag(c.adj_volume, 1)"),
            instruments.clone(),
        ),
        (
            format!("{bar}rolling_mean(c.close, 20)"),
            instruments.clone(),
        ),
        (format!("{bar}wma(c.close, 6)"), instruments.clone()),
        (format!("{bar}rolling_sum(c.close, 4)"), instruments.clone()),
        (format!("{bar}rolling_min(c.close, 7)"), instruments.clone()),
        (format!("{bar}rolling_max(c.close, 7)"), instruments.clone()),
        (
            format!("{bar}rolling_std(c.close, 10)"),
            instruments.clone(),
        ),
        (
            format!("{bar}rolling_mean_abs_dev(c.close, 7)"),
            instruments.clone(),
        ),
        (
            format!("{bar}rolling_zscore(c.close, 5)"),
            instruments.clone(),
        ),
        (
            format!("{bar}ema(c.close, 6, {start})"),
            instruments.clone(),
        ),
        (format!("{bar}rci(c.close, 9)"), instruments.clone()),
        (
            format!("{bar}wilder_mean(c.close, 14, {start})"),
            instruments.clone(),
        ),
        (
            format!("{bar}cumulative_max(c.close, {start})"),
            instruments.clone(),
        ),
        (
            format!("{bar}bars_since(c.close >= 118, {start})"),
            instruments.clone(),
        ),
        // The condition is unknown before the first disclosure: the reason lasts until the
        // first event, across the windows.
        (
            format!("{bar}min_since(c.earnings_in <= 30, c.close, {start})"),
            instruments.clone(),
        ),
        (
            format!("{bar}cumulative_sum(pct_change(c.adj_close), {start})"),
            instruments.clone(),
        ),
        (
            format!(
                "{bar}value_when(lag(c.adj_close, 3) == rolling_max(c.adj_close, 7), lag(c.adj_close, 3), {late_start}) / c.adj_close"
            ),
            instruments.clone(),
        ),
        // The 2nd and 3rd newest peak: the several cells of the state cross the windows.
        (
            format!(
                "{bar}value_when(lag(c.adj_close, 3) == rolling_max(c.adj_close, 7), lag(c.adj_close, 3), {late_start}, nth=2) / c.adj_close"
            ),
            instruments.clone(),
        ),
        (
            format!(
                "{bar}value_when(lag(c.adj_close, 3) == rolling_max(c.adj_close, 7), lag(c.adj_close, 3), {late_start}, nth=3) / c.adj_close"
            ),
            instruments.clone(),
        ),
        (
            format!("{bar}rolling_corr(c.close, c.volume, 20)"),
            instruments.clone(),
        ),
        (
            format!("{bar}rolling_beta(pct_change(c.adj_close), pct_change(c.volume), 7)"),
            instruments.clone(),
        ),
        (
            format!("{bar}rolling_corr(pct_change(c.close), mean(pct_change(c.close)), 10)"),
            instruments.clone(),
        ),
        (
            format!("{bar}pct_change(c.close) - lag(mean(pct_change(c.close)), 1)"),
            instruments.clone(),
        ),
        (
            format!("{sector}c.close - group_mean(c.close, s)"),
            instruments.clone(),
        ),
        (
            format!(
                "{sector}cumulative_sum(group_mean(pct_change(c.close), s) - mean(pct_change(c.close)), {start})"
            ),
            groups.clone(),
        ),
        (format!("{bar}month_start(c.close)"), instruments.clone()),
        (
            format!("{bar}c.close / month_start(c.close) - 1"),
            instruments.clone(),
        ),
        (
            format!("{bar}month_start(mean(pct_change(c.close)))"),
            Targets::Market,
        ),
        (format!("{bar}c.topix100"), instruments.clone()),
        (format!("{bar}c.loanable"), instruments.clone()),
        (format!("{bar}c.market_code"), instruments.clone()),
        (
            format!("{bar}rolling_mean(c.market_code, 5) == 111"),
            instruments.clone(),
        ),
        (
            format!("{bar}c.loanable & c.topix100 | rolling_mean(c.close * c.loanable, 5) > 0"),
            instruments.clone(),
        ),
        (
            format!("{bar}top_n(lag(c.volume, 1) * c.close, 3)"),
            instruments.clone(),
        ),
        (
            format!("{sector}group_top_n(pct_change(c.close), s, 1)"),
            instruments.clone(),
        ),
        (
            format!(
                "{bar}sum(lag(month_start(c.close) * c.topix100, 1) * pct_change(c.close)) / sum(lag(month_start(c.close) * c.topix100, 1))"
            ),
            Targets::Market,
        ),
        (
            format!("{bar}wilder_mean(c.close, 3, {late_start})"),
            instruments.clone(),
        ),
        (
            format!("{bar}rolling_mean(100 * wilder_mean(c.close, 5, {start}), 3)"),
            instruments.clone(),
        ),
        (format!("{bar}c.market_cap / c.close"), instruments.clone()),
        (
            format!(
                "{bar}lag(c.market_cap, 9) / rolling_mean(c.market_cap, 25) + rolling_mean(c.close, 30) / c.close"
            ),
            instruments.clone(),
        ),
        (
            format!(
                "{bar}rank(rolling_mean(c.market_cap, 12)) * lag(pct_change(c.adj_close, 20), 4)"
            ),
            instruments.clone(),
        ),
        (
            format!("{bar}rank(rolling_mean(pct_change(c.close), 3))"),
            instruments.clone(),
        ),
        (
            format!("{bar}rank(lag(c.close, 3)) - rank(c.close)"),
            instruments.clone(),
        ),
        (
            format!("{sector}group_rank(c.close, s)"),
            instruments.clone(),
        ),
        (
            format!("{sector}lag(group_mean(c.close, s), 2)"),
            groups.clone(),
        ),
        (format!("{sector}group_mean(c.close, s)"), groups.clone()),
        (format!("{sector}group_count(c.close, s)"), groups.clone()),
        (format!("{secondary}group_sum(c.close, s)"), groups.clone()),
        (
            format!("{sector}group_rank(lag(c.close, 2), s)"),
            instruments.clone(),
        ),
        (
            format!("{bar}mean(pct_change(c.close, 5))"),
            Targets::Market,
        ),
        (
            "input c: equity_bar\ncount(c.close)".to_owned(),
            Targets::Market,
        ),
    ];
    // Periods that start and end mid-month, on a month's first session, and a short one
    // within one month.
    let periods = [
        (s[40], s[s.len() - 1]),
        (day("2024-03-01"), day("2024-09-30")),
        (s[63], s[200]),
        (day("2024-07-08"), day("2024-07-19")),
    ];
    for (source, targets) in &cases {
        for &(from, to) in &periods {
            with_budget(&mut view, None);
            let whole = lanes(&view, source, from, to, targets.clone());
            assert!(
                whole.iter().any(|lane| lane.1.iter().any(Option::is_some)),
                "{source} {from}..{to}: no known value"
            );
            for months in [1, 2, 5] {
                with_budget(&mut view, Some(months));
                let windowed = lanes(&view, source, from, to, targets.clone());
                assert_same(
                    &windowed,
                    &whole,
                    &format!("{source} {from}..{to} in {months}-month windows"),
                );
            }
        }
    }
}

/// The halted instrument's windows reach back past its two months without rows, so the
/// evaluation starts earlier for it; the other instruments are not evaluated on those days
/// and carry their adjustment factors (a split there) and size categories (a change there)
/// over them. Every instrument's values are those of a period that starts before the halt.
#[test]
fn a_long_halt_starts_its_instrument_earlier_and_the_others_carry_their_states() {
    let (_root, mut view, s) = world();
    let ids: Vec<String> = CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect();
    let instruments = Targets::Instruments(ids);
    let bar = "input primary c: equity_bar\n";
    let (from, to) = (day("2024-05-20"), day("2024-07-31"));
    let earlier = day("2024-01-15");
    let skip =
        s.iter().position(|d| *d == from).unwrap() - s.iter().position(|d| *d >= earlier).unwrap();
    for source in [
        format!("{bar}rolling_mean(c.adj_close, 20)"),
        format!("{bar}rolling_mean(c.adj_close * c.topix100, 20)"),
        format!("{bar}lag(c.adj_volume, 15) / c.adj_volume"),
    ] {
        for months in [None, Some(1), Some(2)] {
            with_budget(&mut view, months);
            let late = lanes(&view, &source, from, to, instruments.clone());
            let long = lanes(&view, &source, earlier, to, instruments.clone());
            let tail: Lanes = long
                .into_iter()
                .map(|(t, v, r)| (t, v[skip..].to_vec(), r[skip..].to_vec()))
                .collect();
            assert_same(
                &late,
                &tail,
                &format!("{source} in {months:?}-month windows"),
            );
            // The halted instrument has its value on the first day.
            assert!(late[5].1[0].is_some(), "{source}: {:?}", late[5].2[0]);
        }
    }
}

/// An evaluation run as a batch job pauses at its safe points (every lane of every window)
/// for a job of a higher priority queued meanwhile, and gives the values it gives alone.
#[test]
fn an_evaluation_paused_at_its_safe_points_gives_the_same_values() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use qrp_data::schedule::{Priority, Scheduler, Weight};

    let (_root, mut view, s) = world();
    with_budget(&mut view, Some(2));
    let ids: Vec<String> = CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[3]);
    let source = format!(
        "input primary c: equity_bar\nrank(rolling_mean(wilder_mean(c.close, 14, {start}), 3))"
    );
    let (from, to) = (s[40], s[s.len() - 1]);
    let alone = lanes(&view, &source, from, to, Targets::Instruments(ids.clone()));

    let scheduler = Scheduler::new(1);
    let ran = Arc::new(AtomicUsize::new(0));
    let mut queued = 0;
    let mut threads = Vec::new();
    let program = compile(&source);
    let request = Request {
        from,
        to,
        targets: Targets::Instruments(ids),
        primary_admission: true,
    };
    let mut out: Lanes = Vec::new();
    let batch = scheduler.submit(Priority::Batch, Weight::Heavy);
    let paused = batch
        .run(|job| {
            evaluate(&program, &view, &request, |lane| {
                // The job queued at the previous lane ran at the safe point before this one.
                assert_eq!(ran.load(Ordering::Acquire), queued);
                let k = match out.iter().position(|(t, _, _)| t == lane.target) {
                    Some(k) => k,
                    None => {
                        out.push((lane.target.to_owned(), Vec::new(), Vec::new()));
                        out.len() - 1
                    }
                };
                let (_, values, reasons) = &mut out[k];
                values.extend(
                    lane.values
                        .iter()
                        .zip(lane.reasons)
                        .map(|(v, r)| r.is_none().then_some(v.to_bits())),
                );
                reasons.extend(lane.reasons.iter().map(|r| r.map(|r| r.code())));
                let live = scheduler.submit(Priority::Live, Weight::Light);
                let ran = Arc::clone(&ran);
                threads.push(std::thread::spawn(move || {
                    live.run(|_| ran.fetch_add(1, Ordering::AcqRel)).unwrap();
                }));
                queued += 1;
                while scheduler.snapshot().waiting == 0 {
                    std::thread::yield_now();
                }
            })
            .unwrap();
            job.paused()
        })
        .unwrap();
    for thread in threads {
        thread.join().unwrap();
    }
    assert!(queued > CODES.len(), "several windows: {queued}");
    assert!(paused > std::time::Duration::ZERO);
    assert_same(&out, &alone, "paused");
}

/// A plan that reads a market capitalization starts each instrument's price windows from its
/// own price observations: an instrument without market capitalizations (all but the third
/// here) has its price windows on the first output day, as when the plan reads none.
#[test]
fn reading_a_market_capitalization_does_not_shorten_the_price_windows() {
    let (_root, view, _s) = world();
    let ids: Vec<String> = CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect();
    let instruments = Targets::Instruments(ids);
    let bar = "input primary c: equity_bar\n";
    let (from, to) = (day("2024-05-20"), day("2024-07-31"));
    let price = lanes(
        &view,
        &format!("{bar}rolling_mean(c.adj_close, 20)"),
        from,
        to,
        instruments.clone(),
    );
    let with_cap = lanes(
        &view,
        &format!("{bar}rolling_mean(c.adj_close, 20) * (mean(c.market_cap) / mean(c.market_cap))"),
        from,
        to,
        instruments,
    );
    assert_same(
        &with_cap,
        &price,
        "rolling_mean with a market capitalization read",
    );
}
