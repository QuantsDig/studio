//! The synthetic market of the demo (docs/spec/runtime.md §1.6): fictional instruments from a
//! fixed seed and formulas, shaped as J-Quants responses and stored through the usual ingest.
//! No external data is read. It only has to make the screens usable, not to resemble a market.

use std::f64::consts::PI;
use std::path::Path;

use serde_json::{Value, json};

use crate::{DataPlane, Date, Publication, Result};

const FROM: &str = "2024-12-02";
const TO: &str = "2026-10-30";
const INSTRUMENTS: u64 = 30;
const SEED: u64 = 20261101;
const SCENARIOS: [&str; 6] = [
    "上昇と押し目",
    "上抜け後の失速",
    "横ばいの往復",
    "緩やかな上昇",
    "急落と回復",
    "下落基調",
];

/// SplitMix64: enough for a fixed, reproducible series, without a dependency.
pub(crate) struct Random(pub(crate) u64);

impl Random {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In `[0, 1)`.
    pub(crate) fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub(crate) fn uniform(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }

    /// Box-Muller.
    pub(crate) fn gauss(&mut self, sigma: f64) -> f64 {
        let radius = (-2.0 * (1.0 - self.unit()).ln()).sqrt();
        sigma * radius * (2.0 * PI * self.unit()).cos()
    }
}

fn cents(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// The daily return the scenario aims at on session `t` (`phase` repeats every 85 sessions).
fn drift(scenario: usize, t: usize, phase: usize) -> f64 {
    let (t, p) = (t as f64, phase);
    match scenario {
        0 if (20..50).contains(&p) => 0.009,
        0 if (50..58).contains(&p) => -0.016,
        0 => 0.0003,
        1 if (24..30).contains(&p) => 0.018,
        1 if (30..38).contains(&p) => -0.026,
        1 => 0.0002,
        2 => 0.007 * (p as f64 * PI / 9.0).cos(),
        3 => 0.0025 + 0.002 * (t / 11.0).sin(),
        4 if (45..49).contains(&p) => -0.05,
        4 if (49..73).contains(&p) => 0.011,
        4 => 0.0005,
        _ if (28..34).contains(&p) => 0.0155,
        _ => -0.0035,
    }
}

/// The responses of every session: `(daily, master, valuation, calendar)`.
fn responses(from: Date, to: Date) -> (Value, Value, Value, Value) {
    let mut days = Vec::new();
    let mut calendar = Vec::new();
    let mut day = from;
    let mut weekday = 0; // `FROM` is a Monday.
    while day <= to {
        let trading = weekday < 5;
        calendar.push(json!({"Date": day.to_string(), "HolDiv": if trading { "1" } else { "0" }}));
        if trading {
            days.push(day.to_string());
        }
        day = day.next();
        weekday = (weekday + 1) % 7;
    }
    let (mut bars, mut masters, mut valuations) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..INSTRUMENTS {
        let mut random = Random(SEED + i);
        let code = format!("SY{:02}0", i + 1);
        let scenario = (i % 6) as usize;
        let name = format!("【合成{:02}】{}", i + 1, SCENARIOS[scenario]);
        let group = (i / 6) as f64;
        let mut previous = 700.0 + 80.0 * i as f64;
        for (t, date) in days.iter().enumerate() {
            let phase = (t + (i as usize / 6) * 9) % 85;
            let change = drift(scenario, t, phase) + random.gauss(0.004 + group * 0.0008);
            let open = cents(previous * random.gauss(0.002).exp());
            let close = cents((previous * change.exp()).max(50.0));
            let high = cents(open.max(close) * (1.0 + random.uniform(0.002, 0.012)));
            let low = cents(open.min(close) * (1.0 - random.uniform(0.002, 0.012)));
            let base = (60_000.0 + i as f64 * 5_500.0) * (1.0 + change.abs() * 35.0);
            let volume = (base * random.uniform(0.7, 1.3) / 100.0).floor() * 100.0;
            bars.push(
                json!({"Date": date, "Code": code, "O": open, "H": high, "L": low, "C": close,
                             "Vo": volume, "Va": (volume * (open + close) / 2.0).round(),
                             "AdjFactor": 1.0}),
            );
            masters.push(
                json!({"Date": date, "Code": code, "CoName": name, "S33": "9999",
                                "S33Nm": "合成データ", "Mkt": "0111", "ScaleCat": "TOPIX Small 2",
                                "Mrgn": "1", "ProdCat": "011"}),
            );
            valuations.push(
                json!({"Date": date, "Code": code, "MktCap": cents(close * (10 + i) as f64)}),
            );
            previous = close;
        }
    }
    (
        json!({"data": bars}),
        json!({"data": masters}),
        json!({"data": valuations}),
        json!({"data": calendar}),
    )
}

/// Stores the synthetic market as the Data Plane of `data_root` (a new directory).
pub fn write(data_root: &Path) -> Result<Publication> {
    let from = Date::parse(FROM).expect("a valid date");
    let to = Date::parse(TO).expect("a valid date");
    let (daily, master, valuation, calendar) = responses(from, to);
    let bytes = |value: &Value| serde_json::to_vec(value).expect("JSON of plain values");
    let plane = DataPlane::new(data_root);
    let mut ingest = plane.ingest()?;
    ingest.add_daily_bars(&bytes(&daily))?;
    ingest.add_master(&bytes(&master))?;
    ingest.add_valuation(&bytes(&valuation))?;
    ingest.add_calendar(&bytes(&calendar), from, to)?;
    ingest.publish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_market_is_whole_fictional_and_the_same_every_time() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path()).unwrap();
        let view = DataPlane::new(dir.path()).open_view().unwrap();
        let coverage = view.daily_market_coverage().unwrap();
        assert_eq!(coverage.instruments, INSTRUMENTS as usize);
        assert_eq!(coverage.first.to_string(), FROM);
        assert_eq!(coverage.last.to_string(), TO);
        assert!(view.instrument_ids().all(|id| id.starts_with("JP_SY")));

        let from = Date::parse(FROM).unwrap();
        let to = Date::parse(TO).unwrap();
        let (daily, master, _, calendar) = responses(from, to);
        assert_eq!(daily, responses(from, to).0);
        let sessions = calendar["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["HolDiv"] == "1")
            .count();
        assert!((495..=505).contains(&sessions), "{sessions}");
        assert!(
            master["data"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["CoName"].as_str().unwrap().contains("合成"))
        );
    }

    /// The 30 instruments of the public demo are what they were: a change in how they are made
    /// (their values, names, order) is a change of the demo, which is to be decided, not
    /// made along with another change (the world of `synthetic_world` is made apart from them).
    #[test]
    fn the_thirty_of_the_demo_are_the_bytes_they_were() {
        let (from, to) = (Date::parse(FROM).unwrap(), Date::parse(TO).unwrap());
        let (daily, master, valuation, calendar) = responses(from, to);
        let mut hash = 0xcbf2_9ce4_8422_2325u64; // FNV-1a
        for part in [&daily, &master, &valuation, &calendar] {
            for byte in serde_json::to_vec(part).unwrap() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        assert_eq!(format!("{hash:016x}"), "070f1988272a55d9");
    }
}
