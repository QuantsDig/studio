//! The synthetic Japanese stocks for pictures and measures at a size (旧Issue 2215): three
//! fictional markets (the `Mkt` classes 0111, 0112, 0113), each with as many instruments as
//! asked, from one fixed seed and formulas. Everything is invented and no external data is
//! read; nothing measured on it says anything about a real market.
//!
//! It is made apart from the 30 instruments of the public demo ([`crate::synthetic`], whose
//! values do not depend on this module and are pinned by a test there): those are made by
//! their number (the noise grows with it, the scenarios repeat every 85 sessions), which is
//! not a rule that stays whole at thousands of instruments. Here nothing depends on the
//! number of an instrument:
//!
//! - A daily change is the sum of four parts: the index every instrument shares, the factor
//!   of the market it is listed in, the factor of its sector (shared across markets), and its
//!   own motion. The loadings of an instrument and the size of its own motion are drawn
//!   from the table of its market, not from its number.
//! - Each of the four has a drift that holds for a stretch of sessions (20 to 100, 60 on
//!   average, drawn from the part's own stream) and then another, so there is no period.
//! - An instrument's stream is made of (seed, market, number in its market) alone, and the
//!   index, the markets and the sectors have streams of their own: **adding a market, or
//!   more instruments to a later market, changes no instrument and no value of the earlier
//!   ones.**
//! - The seed is [`SEED`], fixed before anything was measured: it is not chosen for what it
//!   shows.

use std::path::Path;

use serde_json::{Value, json};

use crate::synthetic::Random;
use crate::{DataPlane, Date, Publication, Result};

/// The seed of the world (the date it was fixed, 2026-12-28, before any result was seen).
pub const SEED: u64 = 20_261_228;
/// The sessions are those of the demo's (weekdays; the calendar of the demo).
pub const FROM: &str = "2024-12-02";
pub const TO: &str = "2026-10-30";

/// How far a day's change may go (a limit up or down, as a market has).
const LIMIT: f64 = 0.20;
/// The drift of a stretch is drawn from a normal of this size (per session) for the index,
/// a market, a sector and an instrument.
const DRIFT_SIGMA: [f64; 4] = [0.0010, 0.0008, 0.0008, 0.0010];
/// The size of the daily noise of the index, of a market (its own `shake` times this), of a
/// sector.
const INDEX_SIGMA: f64 = 0.006;
const SECTOR_SIGMA: f64 = 0.004;

/// The 12 sectors (the exchange's public classification; the companies in it are invented).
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

/// A fictional market: what its instruments are like. Every instrument of it is drawn from
/// these, and from nothing that depends on its number.
pub struct Market {
    /// `Mkt` of the master (what a `markets` restriction names, 111 for `0111`).
    pub code: &'static str,
    pub name: &'static str,
    /// The first letter of the 4 characters of an instrument's code.
    pub letter: char,
    /// The daily size of an instrument's own motion (before its own factor, 0.75 to 1.35).
    pub own: f64,
    /// The daily size of the market's factor.
    pub shake: f64,
    /// The first price lies between these (log-uniform), in yen.
    pub price: (f64, f64),
    /// The shares traded in a session by a middle instrument.
    pub volume: f64,
    /// The shares issued by a middle instrument.
    pub shares: f64,
}

/// The three markets, as they differ in liquidity and in how far a price moves.
pub const MARKETS: [Market; 3] = [
    Market {
        code: "0111",
        name: "合成プライム",
        letter: 'P',
        own: 0.011,
        shake: 0.003,
        price: (600.0, 9000.0),
        volume: 300_000.0,
        shares: 80_000_000.0,
    },
    Market {
        code: "0112",
        name: "合成スタンダード",
        letter: 'T',
        own: 0.016,
        shake: 0.004,
        price: (250.0, 3500.0),
        volume: 90_000.0,
        shares: 20_000_000.0,
    },
    Market {
        code: "0113",
        name: "合成グロース",
        letter: 'G',
        own: 0.024,
        shake: 0.006,
        price: (150.0, 3000.0),
        volume: 40_000.0,
        shares: 10_000_000.0,
    },
];

/// The most instruments of one market (the 3 characters after its letter, in base 36).
pub const MOST_PER_MARKET: usize = 36 * 36 * 36;

/// The stream of what is named by `parts`: the same for the same parts, whatever else is made.
fn stream(parts: &[u64]) -> Random {
    let mut state = SEED;
    for part in parts {
        state = Random(state ^ part.wrapping_mul(0x9E37_79B9_7F4A_7C15)).next();
    }
    Random(state)
}

fn cents(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// The weekdays `FROM` to `TO` and the calendar response that has them (as the demo has).
fn sessions(from: Date, to: Date) -> (Vec<String>, Value) {
    let (mut days, mut calendar) = (Vec::new(), Vec::new());
    let (mut day, mut weekday) = (from, 0); // `FROM` is a Monday.
    while day <= to {
        let trading = weekday < 5;
        calendar.push(json!({"Date": day.to_string(), "HolDiv": if trading { "1" } else { "0" }}));
        if trading {
            days.push(day.to_string());
        }
        day = day.next();
        weekday = (weekday + 1) % 7;
    }
    (days, json!({"data": calendar}))
}

/// A drift per session that holds for a stretch of 20 to 100 sessions and then is drawn
/// again (normal, `sigma` a session): the part of a motion that is not the day's noise.
fn drifts(random: &mut Random, sessions: usize, sigma: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(sessions);
    while out.len() < sessions {
        let length = 20 + (random.next() % 81) as usize;
        let drift = random.gauss(sigma);
        out.extend(std::iter::repeat_n(drift, length.min(sessions - out.len())));
    }
    out
}

/// A factor: its drifts plus its daily noise, per session.
fn factor(parts: &[u64], sessions: usize, drift: f64, noise: f64) -> Vec<f64> {
    let mut random = stream(parts);
    let drift = drifts(&mut random, sessions, drift);
    drift
        .into_iter()
        .map(|drift| drift + random.gauss(noise))
        .collect()
}

/// The 4 characters of the code of instrument `n` of market `market`: the market's letter and
/// `n` in base 36 (digits and capital letters, 3 of them).
pub fn code4(market: usize, n: usize) -> String {
    const DIGITS: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut text = String::with_capacity(4);
    text.push(MARKETS[market].letter);
    for shift in [36 * 36, 36, 1] {
        text.push(char::from(DIGITS[n / shift % 36]));
    }
    text
}

/// What every instrument shares, made once: the sessions, the calendar response, the index,
/// the factor of each market and of each sector.
struct Shared {
    days: Vec<String>,
    calendar: Value,
    index: Vec<f64>,
    markets: Vec<Vec<f64>>,
    sectors: Vec<Vec<f64>>,
}

impl Shared {
    fn new(from: Date, to: Date) -> Shared {
        let (days, calendar) = sessions(from, to);
        let t = days.len();
        Shared {
            index: factor(&[1], t, DRIFT_SIGMA[0], INDEX_SIGMA),
            markets: (0..3)
                .map(|m| factor(&[2, m as u64], t, DRIFT_SIGMA[1], MARKETS[m].shake))
                .collect(),
            sectors: (0..SECTORS.len())
                .map(|s| factor(&[3, s as u64], t, DRIFT_SIGMA[2], SECTOR_SIGMA))
                .collect(),
            days,
            calendar,
        }
    }

    /// The rows of instrument `n` of market `m`, appended to `bars`, `masters` and
    /// `valuations` (one of each per session). Nothing but `(m, n)` and the shared parts
    /// decides them, so the instruments can be made in any groups and any order.
    fn instrument(
        &self,
        m: usize,
        n: usize,
        (bars, masters, valuations): (&mut Vec<Value>, &mut Vec<Value>, &mut Vec<Value>),
    ) {
        let market = &MARKETS[m];
        let t = self.days.len();
        // The draws of the instrument, in this order, from its own stream.
        let mut random = stream(&[4, m as u64, n as u64]);
        let sector = (random.next() % SECTORS.len() as u64) as usize;
        let loadings = [
            random.uniform(0.6, 1.4),
            random.uniform(0.5, 1.5),
            random.uniform(0.5, 1.5),
        ];
        let own = market.own * random.uniform(0.75, 1.35);
        let first = market.price.0 * (market.price.1 / market.price.0).powf(random.unit());
        let liquidity = (0.5 * random.gauss(1.0)).exp();
        let issued = market.shares * (0.7 * random.gauss(1.0)).exp();
        let drift = drifts(&mut random, t, DRIFT_SIGMA[3]);
        let code = format!("{}0", code4(m, n));
        let name = format!("【合成】{}{:04}", market.name, n + 1);
        let mut previous = cents(first);
        for (s, date) in self.days.iter().enumerate() {
            let change = (loadings[0] * self.index[s]
                + loadings[1] * self.markets[m][s]
                + loadings[2] * self.sectors[sector][s]
                + drift[s]
                + random.gauss(own))
            .clamp(-LIMIT, LIMIT);
            let open = cents(previous * random.gauss(0.002).exp());
            let close = cents((previous * change.exp()).max(50.0));
            let high = cents(open.max(close) * (1.0 + random.uniform(0.002, 0.012)));
            let low = cents(open.min(close) * (1.0 - random.uniform(0.002, 0.012)));
            let base = market.volume * liquidity * (1.0 + change.abs() * 35.0);
            let volume = ((base * random.uniform(0.7, 1.3) / 100.0).floor() * 100.0).max(100.0);
            bars.push(
                json!({"Date": date, "Code": code, "O": open, "H": high, "L": low, "C": close,
                       "Vo": volume, "Va": (volume * (open + close) / 2.0).round(),
                       "AdjFactor": 1.0}),
            );
            masters.push(json!({"Date": date, "Code": code, "CoName": name,
                "S33": SECTORS[sector].0, "S33Nm": SECTORS[sector].1, "Mkt": market.code,
                "MktNm": market.name, "ScaleCat": "TOPIX Small 2", "Mrgn": "1",
                "ProdCat": "011"}));
            valuations.push(json!({"Date": date, "Code": code,
                "MktCap": (close * issued).round()}));
            previous = close;
        }
    }
}

/// The responses of every session, `(daily, master, valuation, calendar)`, of `counts[m]`
/// instruments of market `m`.
pub fn responses(from: Date, to: Date, counts: [usize; 3]) -> (Value, Value, Value, Value) {
    let shared = Shared::new(from, to);
    let (mut bars, mut masters, mut valuations) = (Vec::new(), Vec::new(), Vec::new());
    for (m, count) in counts.iter().enumerate() {
        for n in 0..(*count).min(MOST_PER_MARKET) {
            shared.instrument(m, n, (&mut bars, &mut masters, &mut valuations));
        }
    }
    (
        json!({"data": bars}),
        json!({"data": masters}),
        json!({"data": valuations}),
        shared.calendar,
    )
}

/// How many instruments are made and handed over at a time by [`write`]: a response of the
/// whole world is gigabytes of JSON at thousands of instruments, a group of this many is not.
pub const GROUP: usize = 100;

/// Stores the world of `counts[m]` instruments in market `m` as the Data Plane of `data_root`
/// (a new directory), and the mark that makes a Service take the root for synthetic pictures
/// ([`crate::showcase::MARK`]). The instruments are made and handed over in groups of
/// [`GROUP`]; the stored rows are the same as of the whole at once.
pub fn write(data_root: &Path, counts: [usize; 3]) -> Result<Publication> {
    let from = Date::parse(FROM).expect("a valid date");
    let to = Date::parse(TO).expect("a valid date");
    let shared = Shared::new(from, to);
    let bytes = |value: Vec<Value>| serde_json::to_vec(&json!({"data": value})).expect("JSON");
    let plane = DataPlane::new(data_root);
    let mut ingest = plane.ingest()?;
    let mut all = Vec::new();
    for (m, count) in counts.iter().enumerate() {
        all.extend((0..(*count).min(MOST_PER_MARKET)).map(|n| (m, n)));
    }
    for group in all.chunks(GROUP) {
        let (mut bars, mut masters, mut valuations) = (Vec::new(), Vec::new(), Vec::new());
        for &(m, n) in group {
            shared.instrument(m, n, (&mut bars, &mut masters, &mut valuations));
        }
        ingest.add_daily_bars(&bytes(bars))?;
        ingest.add_master(&bytes(masters))?;
        ingest.add_valuation(&bytes(valuations))?;
    }
    ingest.add_calendar(
        &serde_json::to_vec(&shared.calendar).expect("JSON"),
        from,
        to,
    )?;
    let published = ingest.publish()?;
    std::fs::write(
        data_root.join(crate::showcase::MARK),
        "Synthetic data for pictures. No real market data.\n",
    )?;
    Ok(published)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days() -> (Date, Date) {
        (Date::parse(FROM).unwrap(), Date::parse(TO).unwrap())
    }

    /// The rows of the first market are the same whatever is added after it, and the second
    /// market's are the same with or without the third.
    #[test]
    fn adding_a_market_changes_nothing_of_the_earlier_ones() {
        let (from, to) = days();
        let rows = |counts: [usize; 3], market: &str| -> Vec<Value> {
            let (daily, master, ..) = responses(from, to, counts);
            let in_market: std::collections::HashSet<String> = master["data"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| row["Mkt"] == market)
                .map(|row| row["Code"].as_str().unwrap().to_owned())
                .collect();
            daily["data"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| in_market.contains(row["Code"].as_str().unwrap()))
                .cloned()
                .collect()
        };
        let alone = rows([5, 0, 0], "0111");
        assert!(!alone.is_empty());
        assert_eq!(alone, rows([5, 4, 0], "0111"));
        assert_eq!(alone, rows([5, 4, 3], "0111"));
        assert_eq!(alone, rows([5, 9, 7], "0111"));
        let second = rows([5, 4, 0], "0112");
        assert_eq!(second, rows([5, 4, 3], "0112"));
        assert_eq!(
            second,
            rows([2, 4, 3], "0112"),
            "nor does the first market's number"
        );
        // A market with more instruments: the first ones are the same.
        let more = rows([5, 9, 0], "0112");
        assert_eq!(more[..second.len()], second[..]);
    }

    /// What the world of 3 instruments in each market is, pinned (FNV-1a over the four
    /// responses' JSON) so that the way it is made and handed over can change without it.
    #[test]
    fn the_nine_of_three_markets_are_the_bytes_they_were() {
        let (from, to) = days();
        let (daily, master, valuation, calendar) = responses(from, to, [3, 3, 3]);
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for part in [daily, master, valuation, calendar] {
            for byte in serde_json::to_vec(&part).unwrap() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        assert_eq!(format!("{hash:016x}"), "6b2011451ffac2c0");
    }

    #[test]
    fn it_is_the_same_every_time_and_the_codes_are_whole_and_apart() {
        let (from, to) = days();
        let counts = [3, 3, 3];
        assert_eq!(responses(from, to, counts).0, responses(from, to, counts).0);
        let (daily, master, valuation, _) = responses(from, to, counts);
        let sessions = daily["data"].as_array().unwrap().len() / 9;
        let codes: std::collections::BTreeSet<&str> = daily["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["Code"].as_str().unwrap())
            .collect();
        assert_eq!(codes.len(), 9);
        assert!(
            codes
                .iter()
                .all(|code| code.len() == 5 && code.ends_with('0'))
        );
        for part in [&master, &valuation] {
            assert_eq!(part["data"].as_array().unwrap().len(), 9 * sessions);
        }
        assert!(
            master["data"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["CoName"].as_str().unwrap().contains("合成"))
        );
        // The code of the last of the 46,656 of a market is whole.
        assert_eq!(code4(2, MOST_PER_MARKET - 1), "GZZZ");
        assert_eq!(code4(0, 0), "P000");
    }

    #[test]
    fn it_is_stored_and_read_as_the_instruments_of_three_markets() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), [4, 3, 2]).unwrap();
        let view = DataPlane::new(dir.path()).open_view().unwrap();
        let coverage = view.daily_market_coverage().unwrap();
        assert_eq!(coverage.instruments, 9);
        assert_eq!(coverage.first.to_string(), FROM);
        assert_eq!(coverage.last.to_string(), TO);
        assert!(view.instrument_ids().any(|id| id == "JP_P000"));
        assert!(view.instrument_ids().any(|id| id == "JP_G001"));
    }

    /// Handed over in groups, none is missed or taken twice at the seams of the groups, and the
    /// root carries the mark of a showcase.
    #[test]
    fn the_groups_leave_no_instrument_out_and_none_twice() {
        let dir = tempfile::tempdir().unwrap();
        let counts = [GROUP + 3, 2, GROUP - 1];
        write(dir.path(), counts).unwrap();
        assert!(crate::showcase::is_showcase(dir.path()));
        let view = DataPlane::new(dir.path()).open_view().unwrap();
        let coverage = view.daily_market_coverage().unwrap();
        assert_eq!(coverage.instruments, counts.iter().sum::<usize>());
        assert_eq!(view.instrument_ids().count(), counts.iter().sum::<usize>());
        let ids: std::collections::HashSet<&str> = view.instrument_ids().collect();
        for (m, count) in counts.iter().enumerate() {
            for n in [0, GROUP - 1, GROUP, *count - 1] {
                if n < *count {
                    let id = format!("JP_{}", code4(m, n));
                    assert!(ids.contains(id.as_str()), "{id}");
                }
            }
        }
    }
}
