//! The synthetic market for pictures that are shown to others (docs/spec/runtime.md §1.7):
//! the handbook's screenshots, an article. Like the demo ([`crate::synthetic`]) everything is
//! fictional, from a fixed seed and formulas, and no external data is read; unlike it, it
//! fills every screen: five years of 120 instruments in sectors and sizes that move with a
//! market of their own, an index, share splits, quarterly results with forecasts and their
//! announced dates, the dollar's daily rate and 1-minute bars of the currency pairs.
//!
//! It is stored through the usual ingest as an ordinary Data Plane. Nothing measured on it
//! says anything about a real market.

use std::path::Path;

use serde_json::{Value, json};

use crate::synthetic::Random;
use crate::{DataPlane, Date, FX_MINUTE_MICROS, FX_REAL_PAIRS, FxBar, Publication, Result};

pub const FROM: &str = "2021-11-01";
pub const TO: &str = "2026-10-30";
pub const INSTRUMENTS: usize = 120;
const SEED: u64 = 20261125;
/// The days of 1-minute bars before the end of `TO`: the first pair's, and the others'.
const FX_DAYS: [i64; 2] = [180, 20];

/// (code, name) of the sectors the instruments are spread over. The classification is the
/// exchange's public one; the companies in it are invented.
const SECTORS: [(&str, &str); 12] = [
    ("3650", "電気機器"),
    ("5250", "情報･通信業"),
    ("3700", "輸送用機器"),
    ("3600", "機械"),
    ("3200", "化学"),
    ("3250", "医薬品"),
    ("3050", "食料品"),
    ("6100", "小売業"),
    ("9050", "サービス業"),
    ("7050", "銀行業"),
    ("2050", "建設業"),
    ("8050", "不動産業"),
];

/// The halves of the invented company names.
const HEADS: [&str; 15] = [
    "あおば",
    "みなと",
    "ひかり",
    "こだま",
    "つばさ",
    "はやて",
    "のぞみ",
    "あかね",
    "しらゆき",
    "やまびこ",
    "かもめ",
    "すずらん",
    "ときわ",
    "わかば",
    "ほくと",
];
const TAILS: [&str; 12] = [
    "電子",
    "システムズ",
    "自動車部品",
    "精機",
    "ケミカル",
    "製薬",
    "食品",
    "ストアーズ",
    "サービス",
    "銀行",
    "建設",
    "不動産",
];

/// The market's own weather, repeated: (sessions, daily drift, daily volatility).
const REGIMES: [(usize, f64, f64); 7] = [
    (150, 0.0009, 0.006),
    (70, -0.0016, 0.011),
    (110, 0.0001, 0.005),
    (130, 0.0011, 0.007),
    (45, -0.0028, 0.016),
    (90, 0.0016, 0.009),
    (120, 0.0000, 0.006),
];

/// The currency pairs' levels at the start of their minutes (invented).
const FX_LEVELS: [f64; 14] = [
    148.20, 160.40, 187.90, 96.70, 88.30, 107.60, 168.10, 1.0820, 1.2680, 0.6520, 0.5960, 1.3770,
    0.8810, 0.8530,
];

fn round(value: f64, unit: f64) -> f64 {
    (value / unit).round() * unit
}

/// A price on the exchange's grid, coarser the higher it is (not the exchange's own table).
fn tick(price: f64) -> f64 {
    let unit = if price < 1000.0 {
        0.1
    } else if price < 5000.0 {
        0.5
    } else {
        1.0
    };
    (round(price, unit) * 10.0).round() / 10.0
}

/// The weekday of `day`, 0 for Monday (day 0 is 1970-01-01, a Thursday).
fn weekday(day: Date) -> i32 {
    (day.0 + 3).rem_euclid(7)
}

/// The exchange's sessions of the period by the rule calendar (weekdays where it has no rule).
fn sessions(from: Date, to: Date) -> (Vec<Date>, Value) {
    let (mut days, mut calendar) = (Vec::new(), Vec::new());
    let mut day = from;
    while day <= to {
        let open = crate::jp_is_session(day).unwrap_or(weekday(day) < 5);
        calendar.push(json!({"Date": day.to_string(), "HolDiv": if open { "1" } else { "0" }}));
        if open {
            days.push(day);
        }
        day = day.next();
    }
    (days, json!({"data": calendar}))
}

/// One invented company.
struct Company {
    code: String,
    name: String,
    sector: usize,
    market: &'static str,
    /// The session it is listed from.
    listed: usize,
    /// The session its shares are split 1:2 at.
    split: Option<usize>,
    beta: f64,
    noise: f64,
    price: f64,
    shares: f64,
    /// The share of its shares traded on a quiet day.
    turnover: f64,
    /// The month its fiscal year ends in.
    fy_month: u32,
    /// Days after a quarter's end until it reports.
    report_after: i32,
    sales: f64,
    margin: f64,
    growth: f64,
    /// Its equity for each yen of market value at the start.
    book: f64,
    payout: f64,
}

fn companies(random: &mut Random) -> Vec<Company> {
    (0..INSTRUMENTS)
        .map(|i| {
            let sector = i % SECTORS.len();
            let price = (random.uniform(300.0f64.ln(), 7000.0f64.ln())).exp();
            // From about 5 billion to 8 trillion yen of market value.
            let value = (random.uniform(5e9f64.ln(), 8e12f64.ln())).exp();
            let margin = random.uniform(0.03, 0.18);
            Company {
                code: format!("S{:03}0", i + 1),
                name: format!(
                    "【合成】{}{}",
                    HEADS[(i / SECTORS.len() + i * 7) % HEADS.len()],
                    TAILS[sector]
                ),
                sector,
                market: match i % 10 {
                    0..=6 => "0111",
                    7 | 8 => "0112",
                    _ => "0113",
                },
                listed: if i % 23 == 22 { 200 + i * 3 } else { 0 },
                split: (i % 17 == 6).then_some(380 + i * 5),
                beta: random.uniform(0.5, 1.5),
                noise: random.uniform(0.008, 0.02),
                price,
                shares: round(value / price, 1000.0),
                turnover: random.uniform(0.0015, 0.012),
                fy_month: if i % 6 == 5 { 12 } else { 3 },
                report_after: 30 + (i as i32 * 5) % 16,
                sales: value * random.uniform(0.3, 2.5),
                margin,
                growth: random.uniform(-0.04, 0.16),
                book: random.uniform(0.25, 1.8),
                payout: if i % 8 == 7 {
                    0.0
                } else {
                    random.uniform(0.15, 0.5)
                },
            }
        })
        .collect()
}

/// A quarter's report of a company: the session it comes out at and what it says.
struct Report {
    session: usize,
    /// How far the results are from what was expected (drives the day's price).
    surprise: f64,
    row: Value,
    /// The announcement of the date, published some sessions before.
    schedule: Value,
}

/// The reports of company `i` over `days` (cumulative figures within a fiscal year, as the
/// source states them).
fn reports(i: usize, company: &Company, days: &[Date], random: &mut Random) -> Vec<Report> {
    let mut out = Vec::new();
    let (first_year, _, _) = days[0].ymd();
    let (last_year, _, _) = days[days.len() - 1].ymd();
    // The fiscal year's progress at each quarter: 1Q..FY.
    let mut year_sales = company.sales;
    let mut equity = company.price * company.shares * company.book;
    for year in first_year - 1..=last_year + 1 {
        // March and December both end on the 31st.
        let fy_end = Date::from_ymd(year, company.fy_month, 31).expect("a month's last day");
        let growth = company.growth + random.gauss(0.05);
        year_sales *= 1.0 + growth;
        let margin = (company.margin + random.gauss(0.015)).max(0.005);
        let mut so_far = 0.0;
        for (quarter, name) in ["1Q", "2Q", "3Q", "FY"].into_iter().enumerate() {
            // The quarter ends 9, 6, 3 and 0 months before the fiscal year's end.
            let months_back = 9 - 3 * quarter as i32;
            let (mut y, mut m) = (year, company.fy_month as i32 - months_back);
            while m <= 0 {
                m += 12;
                y -= 1;
            }
            let last_day = match m {
                3 | 12 => 31,
                _ => 30,
            };
            let quarter_end = Date::from_ymd(y, m as u32, last_day).expect("a quarter's last day");
            let surprise = random.gauss(1.0);
            so_far += 0.25 + random.gauss(0.02) + surprise * 0.012;
            let due = Date(quarter_end.0 + company.report_after + if quarter == 3 { 8 } else { 0 });
            let Some(session) = days.iter().position(|d| *d >= due) else {
                // After the data's last day: only its date is announced, when it is near.
                let last = days.len() - 1;
                if due.0 - days[last].0 <= 45 {
                    let on = Date(due.0 + [0, 0, 0, 0, 0, 2, 1][weekday(due) as usize]);
                    out.push(Report {
                        session: usize::MAX,
                        surprise: 0.0,
                        row: Value::Null,
                        schedule: json!({
                            "Code": company.code,
                            "PubDate": days[last - 3 - i % 12].to_string(),
                            "SchDate": on.to_string(),
                            "FQName": name,
                        }),
                    });
                }
                continue;
            };
            if session < company.listed.max(1) || days[session].0 - due.0 > 10 {
                continue;
            }
            // The shares as they are when the report comes out.
            let shares = company.shares
                * if company.split.is_some_and(|s| s <= session) {
                    2.0
                } else {
                    1.0
                };
            let figure = |value: f64| format!("{:.0}", value);
            let per_share = |value: f64| format!("{:.2}", value / shares);
            let sales = year_sales * so_far;
            let op = sales * margin * (1.0 + surprise * 0.06);
            let np = op * 0.68;
            let year_op = year_sales * margin;
            let dividend = year_op * 0.68 * company.payout;
            if quarter == 3 {
                equity += np - dividend;
            }
            let mut row = json!({
                "Code": company.code,
                "DiscDate": days[session].to_string(),
                "DiscTime": if i.is_multiple_of(3) { "11:30:00" } else { "15:30:00" },
                "DiscNo": format!("{}{:03}{}", days[session].to_string().replace('-', ""), i, quarter),
                "DocType": format!("{name}FinancialStatements_Consolidated_JP"),
                "CurPerType": name,
                "CurFYEn": fy_end.to_string(),
                "Sales": figure(sales),
                "OP": figure(op),
                "NP": figure(np),
                "EPS": per_share(np),
                "ShEq": figure(equity),
                "TA": figure(equity * 2.6),
                "BPS": per_share(equity),
            });
            if quarter == 3 {
                // The year's report states the next year's forecast and this year's dividend.
                let next = year_sales * (1.0 + company.growth);
                let next_end = Date::from_ymd(year + 1, company.fy_month, 31).expect("a day");
                row["NxtFYEn"] = json!(next_end.to_string());
                row["NxFSales"] = json!(figure(next));
                row["NxFOP"] = json!(figure(next * company.margin));
                row["NxFNp"] = json!(figure(next * company.margin * 0.68));
                row["NxFEPS"] = json!(per_share(next * company.margin * 0.68));
                row["DivAnn"] = json!(per_share(dividend));
                row["NxFDivAnn"] = json!(per_share(dividend * (1.0 + company.growth)));
                // And the year's cash flows: more comes in from operations than the profit
                // (depreciation), a part of the sales goes into investments, and the
                // dividend goes out.
                row["CFO"] = json!(figure(np * 1.3));
                row["CFI"] = json!(figure(-sales * 0.04));
                row["CFF"] = json!(figure(-dividend));
                row["CashEq"] = json!(figure(equity * 0.3));
            } else {
                row["FSales"] = json!(figure(year_sales));
                row["FOP"] = json!(figure(year_op));
                row["FNP"] = json!(figure(year_op * 0.68));
                row["FEPS"] = json!(per_share(year_op * 0.68));
                row["FDivAnn"] = json!(per_share(dividend));
            }
            let announced = session.saturating_sub(18).max(company.listed);
            out.push(Report {
                session,
                surprise,
                row,
                schedule: json!({
                    "Code": company.code,
                    "PubDate": days[announced].to_string(),
                    "SchDate": days[session].to_string(),
                    "FQName": name,
                }),
            });
        }
    }
    out
}

/// The equities' side: `(daily, master, valuation, topix, summaries, schedules)`.
fn equities(days: &[Date]) -> [Value; 6] {
    let mut random = Random(SEED);
    let companies = companies(&mut random);
    // The market's and the sectors' daily moves.
    let mut market = Vec::with_capacity(days.len());
    let (mut regime, mut left) = (0, REGIMES[0].0);
    for _ in days {
        if left == 0 {
            regime = (regime + 1) % REGIMES.len();
            left = REGIMES[regime].0;
        }
        left -= 1;
        let (_, drift, volatility) = REGIMES[regime];
        market.push(drift + random.gauss(volatility));
    }
    let sectors: Vec<Vec<f64>> = (0..SECTORS.len())
        .map(|s| {
            let lean = (s as f64 - 5.5) * 0.00006;
            days.iter()
                .enumerate()
                .map(|(t, _)| {
                    lean * ((t as f64 / 160.0 + s as f64).sin()) * 6.0 + random.gauss(0.004)
                })
                .collect()
        })
        .collect();
    let (mut bars, mut masters, mut valuations) = (Vec::new(), Vec::new(), Vec::new());
    let (mut summaries, mut schedules) = (Vec::new(), Vec::new());
    // The market value at each close of the companies listed before the day, and theirs at
    // the close before: the index moves by the ratio (a listing does not move it).
    let mut value_now = vec![0.0; days.len()];
    let mut value_before = vec![0.0; days.len()];
    for (i, company) in companies.iter().enumerate() {
        let mut random = Random(SEED + 1 + i as u64);
        let reports = reports(i, company, days, &mut random);
        let mut next_report = 0;
        let (mut previous, mut shares) = (company.price, company.shares);
        for (t, day) in days.iter().enumerate().skip(company.listed) {
            let split = company.split == Some(t);
            if split {
                previous /= 2.0;
                shares *= 2.0;
            }
            let mut gap = random.gauss(0.004);
            while reports.get(next_report).is_some_and(|r| r.session < t) {
                next_report += 1;
            }
            let reported = reports.get(next_report).filter(|r| r.session == t);
            if let Some(report) = reported {
                // The results move the price at the next open, or in the afternoon when they
                // come out at noon; here, on the day itself.
                gap += report.surprise * 0.035;
            }
            let own = random.gauss(company.noise);
            let change = company.beta * market[t] + sectors[company.sector][t] + own;
            let open = tick((previous * gap.exp()).max(30.0));
            let close = tick((open * (change - gap * 0.3).exp()).max(30.0));
            let high = tick(open.max(close) * (1.0 + random.uniform(0.001, 0.012)));
            let low = tick(open.min(close) * (1.0 - random.uniform(0.001, 0.012)));
            let busy = 1.0
                + (change.abs() + gap.abs()) * 28.0
                + if reported.is_some() { 2.0 } else { 0.0 };
            let volume = round(
                shares * company.turnover * busy * random.uniform(0.6, 1.4),
                100.0,
            )
            .max(100.0);
            let date = day.to_string();
            bars.push(json!({"Date": date, "Code": company.code, "O": open, "H": high, "L": low,
                "C": close, "Vo": volume, "Va": (volume * (open + close + high + low) / 4.0).round(),
                "AdjFactor": if split { 0.5 } else { 1.0 }}));
            let value = close * shares;
            let scale = match value {
                v if v >= 3e12 => "TOPIX Core30",
                v if v >= 8e11 => "TOPIX Large70",
                v if v >= 1e11 => "TOPIX Mid400",
                v if v >= 3e10 => "TOPIX Small 1",
                _ => "TOPIX Small 2",
            };
            masters.push(
                json!({"Date": date, "Code": company.code, "CoName": company.name,
                "S33": SECTORS[company.sector].0, "S33Nm": SECTORS[company.sector].1,
                "Mkt": company.market, "ScaleCat": scale, "Mrgn": "1", "ProdCat": "011"}),
            );
            valuations.push(json!({"Date": date, "Code": company.code, "MktCap": value.round()}));
            if t > company.listed {
                value_now[t] += value;
                value_before[t] += previous * shares;
            }
            previous = close;
        }
        for report in reports {
            if !report.row.is_null() {
                summaries.push(report.row);
            }
            schedules.push(report.schedule);
        }
    }
    let mut level = 2000.0;
    let mut index = Vec::with_capacity(days.len());
    for (t, day) in days.iter().enumerate() {
        let before = level;
        if value_before[t] > 0.0 {
            level *= value_now[t] / value_before[t];
        }
        let open = before * (1.0 + random.gauss(0.0015));
        let high = open.max(level) * (1.0 + random.uniform(0.0005, 0.004));
        let low = open.min(level) * (1.0 - random.uniform(0.0005, 0.004));
        let two = |x: f64| (x * 100.0).round() / 100.0;
        index.push(json!({"Date": day.to_string(), "O": two(open), "H": two(high), "L": two(low), "C": two(level)}));
    }
    [
        json!({"data": bars}),
        json!({"data": masters}),
        json!({"data": valuations}),
        json!({"data": index}),
        json!({"data": summaries}),
        json!({"data": schedules}),
    ]
}

/// The dollar's daily rate over `days` as the central bank's response: where the dollar's
/// minutes are, their bid at 17:00 in Tokyo; before them a walk that ends where they begin.
fn dollar(days: &[Date], minutes: &[FxBar]) -> Value {
    let mut random = Random(SEED ^ 0xD011);
    let at_five: std::collections::BTreeMap<i64, f64> = minutes
        .iter()
        .filter(|bar| (bar.open_time / 1_000_000).rem_euclid(86_400) == 8 * 3600)
        .map(|bar| ((bar.open_time / 1_000_000).div_euclid(86_400), bar.bid[0]))
        .collect();
    let mut values = vec![0.0; days.len()];
    let mut level = minutes.first().map_or(FX_LEVELS[0], |bar| bar.bid[0]);
    for (value, day) in values.iter_mut().zip(days).rev() {
        *value = match at_five.get(&(day.0 as i64)) {
            Some(rate) => *rate,
            None => {
                level *= (random.gauss(0.0045) - 0.00018).exp();
                level
            }
        };
        *value = (*value * 100.0).round() / 100.0;
    }
    json!({"STATUS": 200, "RESULTSET": [{"SERIES_CODE": crate::USDJPY_SERIES, "VALUES": {
        "SURVEY_DATES": days.iter().map(|d| d.to_string().replace('-', "")).collect::<Vec<_>>(),
        "VALUES": values,
    }}]})
}

/// The 1-minute bars of pair `n` for the `days` days before `end` (UTC seconds): none from
/// Friday 21:00 to Sunday 21:00, livelier where Tokyo, London and New York open.
fn minutes(n: usize, end: i64, days: i64) -> Vec<FxBar> {
    const MINUTE: i64 = 60;
    let mut random = Random(SEED ^ (0xF0 + n as u64));
    let pip = crate::fx_pip_size(FX_REAL_PAIRS[n]);
    let spread = pip
        * [
            0.2, 0.5, 0.9, 0.6, 0.8, 1.2, 1.4, 0.3, 0.8, 0.7, 1.2, 1.4, 1.5, 0.9,
        ][n];
    let start = end - days * 86_400;
    let mut level = FX_LEVELS[n];
    let mut lean = 0.0;
    let mut bars = Vec::with_capacity((days * 1030) as usize);
    let mut time = start;
    while time < end {
        let day = Date((time.div_euclid(86_400)) as i32);
        let hour = time.rem_euclid(86_400) / 3600;
        let closed = match weekday(day) {
            4 => hour >= 21,
            5 => true,
            6 => hour < 21,
            _ => false,
        };
        if closed {
            time += MINUTE;
            continue;
        }
        // A lean that lasts hours makes the swings a chart shows; it turns slowly.
        if time % (240 * MINUTE) == 0 {
            lean = random.gauss(0.000012);
        }
        let lively = match hour {
            0 | 1 => 1.5,
            7 | 8 => 1.7,
            12..=15 => 2.0,
            21 | 22 => 0.5,
            _ => 1.0,
        };
        let sigma = 0.00011 * lively;
        let open = level;
        let close = open * (lean + random.gauss(sigma)).exp();
        let high = open.max(close) * (1.0 + random.uniform(0.0, sigma * 0.9));
        let low = open.min(close) * (1.0 - random.uniform(0.0, sigma * 0.9));
        let grid = |x: f64| round(x, pip / 10.0);
        let wide = spread * if hour == 21 { 4.0 } else { 1.0 };
        let bid = [grid(open), grid(high), grid(low), grid(close)];
        bars.push(FxBar {
            open_time: time * 1_000_000,
            bid,
            ask: bid.map(|x| grid(x + wide)),
        });
        debug_assert_eq!((time * 1_000_000) % FX_MINUTE_MICROS, 0);
        level = close;
        time += MINUTE;
    }
    bars
}

/// The mark a showcase's data root carries beside its Data Plane: the screens say that what
/// they show is synthetic data for pictures (docs/spec/runtime.md §1.6.1).
pub const MARK: &str = "SHOWCASE";

/// Whether `data_root` holds a showcase.
pub fn is_showcase(data_root: &Path) -> bool {
    data_root.join(MARK).is_file()
}

/// 21:00 UTC of `day` (06:00 in Japan the next morning): the week's end on a Friday.
pub fn evening_of(day: Date) -> i64 {
    (day.0 as i64 + 1) * 86_400 - 3 * 3600
}

/// Stores the showcase market as the Data Plane of `data_root` (a new directory).
pub fn write(data_root: &Path) -> Result<Publication> {
    let to = Date::parse(TO).expect("a valid date");
    write_until(data_root, to, evening_of(to))
}

/// The same with `to` as the last day, for pictures of the screens that count the days since
/// the data's last one. Another last day gives another market (the series are drawn for the
/// whole period at once), the same every time for the same day.
/// The 1-minute bars end at `fx_end` (UTC seconds; the minute that begins there is the first
/// left out), so that a picture taken at that time shows them current.
pub fn write_until(data_root: &Path, to: Date, fx_end: i64) -> Result<Publication> {
    let from = Date::parse(FROM).expect("a valid date");
    store(data_root, from, to, fx_end, FX_DAYS)
}

fn store(
    data_root: &Path,
    from: Date,
    to: Date,
    fx_end: i64,
    fx_days: [i64; 2],
) -> Result<Publication> {
    let (days, calendar) = sessions(from, to);
    let [daily, master, valuation, topix, summaries, schedules] = equities(&days);
    let bytes = |value: &Value| serde_json::to_vec(value).expect("JSON of plain values");
    let plane = DataPlane::new(data_root);
    let mut ingest = plane.ingest()?;
    ingest.add_daily_bars(&bytes(&daily))?;
    ingest.add_master(&bytes(&master))?;
    ingest.add_valuation(&bytes(&valuation))?;
    ingest.add_topix(&bytes(&topix))?;
    ingest.add_calendar(&bytes(&calendar), from, to)?;
    let with_previous: Vec<(Date, Option<Date>)> = days
        .iter()
        .enumerate()
        .map(|(t, day)| (*day, t.checked_sub(1).map(|p| days[p])))
        .collect();
    ingest.add_fins(&[&bytes(&summaries)], &[&bytes(&schedules)], &with_previous)?;
    for (n, pair) in FX_REAL_PAIRS.iter().enumerate() {
        let bars = minutes(n, fx_end, fx_days[n.min(1)]);
        if n == 0 {
            ingest.add_boj_usdjpy(&bytes(&dollar(&days, &bars)), from, to)?;
        }
        ingest.add_fx_bars(pair, &bars)?;
    }
    let published = ingest.publish()?;
    let mark = data_root.join(MARK);
    std::fs::write(&mark, "Synthetic data for pictures. No real market data.\n")
        .map_err(crate::Error::Io)?;
    Ok(published)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_showcase_is_whole_fictional_fills_every_relation_and_is_the_same_every_time() {
        let from = Date::parse(FROM).unwrap();
        let to = Date::parse(TO).unwrap();
        let (days, _) = sessions(from, to);
        assert!((1200..=1260).contains(&days.len()), "{}", days.len());
        let [daily, master, _, topix, summaries, schedules] = equities(&days);
        assert_eq!(equities(&days[..40]), equities(&days[..40]));
        let rows = |value: &Value| value["data"].as_array().unwrap().clone();
        assert!(rows(&master).iter().all(|m| {
            m["CoName"].as_str().unwrap().starts_with("【合成】")
                && m["Code"].as_str().unwrap().starts_with('S')
        }));
        assert_eq!(rows(&topix).len(), days.len());
        // Every company reports each quarter it is listed for, with its date announced.
        assert!(
            rows(&summaries).len() > INSTRUMENTS * 17,
            "{}",
            rows(&summaries).len()
        );
        let announced = rows(&schedules).len() - rows(&summaries).len();
        assert!((40..=INSTRUMENTS).contains(&announced), "{announced}");
        // The prices stay prices, the index stays an index.
        assert!(rows(&daily).iter().all(|b| {
            let of = |k: &str| b[k].as_f64().unwrap();
            of("L") <= of("O").min(of("C")) && of("H") >= of("O").max(of("C")) && of("L") >= 20.0
        }));
        let level = |row: &Value| row["C"].as_f64().unwrap();
        let levels: Vec<f64> = rows(&topix).iter().map(level).collect();
        assert!(
            levels.iter().all(|l| (600.0..9000.0).contains(l)),
            "{levels:?}"
        );
        assert!(levels.windows(2).all(|w| (w[1] / w[0] - 1.0).abs() < 0.12));
        // The minutes of a week: none in the weekend, the ask above the bid.
        let week = minutes(0, evening_of(to), 7);
        assert!((7000..7300).contains(&week.len()), "{}", week.len());
        assert!(
            week.iter()
                .all(|b| b.ask[3] > b.bid[3] && b.bid[1] >= b.bid[2])
        );
        assert_eq!(week, minutes(0, evening_of(to), 7));
    }

    #[test]
    fn it_is_stored_as_a_data_plane() {
        let dir = tempfile::tempdir().unwrap();
        // Half a year of it: the whole is the same code over more days.
        let (from, to) = (Date::parse("2026-05-01").unwrap(), Date::parse(TO).unwrap());
        store(dir.path(), from, to, evening_of(to) - 3600, [3, 1]).unwrap();
        assert!(is_showcase(dir.path()));
        let view = DataPlane::new(dir.path()).open_view().unwrap();
        let coverage = view.daily_market_coverage().unwrap();
        // The five that list later in the whole period are not in this half year.
        assert_eq!(coverage.instruments, INSTRUMENTS - 5);
        assert_eq!(coverage.last.to_string(), TO);
        assert!(view.instrument_ids().all(|id| id.starts_with("JP_S")));
    }
}
