//! The swap points GMOコイン's 外国為替FX grants, kept beside the Data Plane as one text file
//! (`<data_root>/series/fx_swap.csv`, docs/spec/data.md §4.18): it is no relation, so the Data
//! Plane's format does not know it, and removing the file removes the swaps.
//!
//! A row says that for the day `date` (JST) GMO told `sell` and `buy` (yen per 10,000 units of
//! the pair, as the source's strings say them) for `days` days, and `known`, the first day
//! (UTC) a reader may use the row. GMO tells a day's swap before the day as a planned amount
//! that may change, so one `date` and `pair` may have several rows: a reader at a day reads,
//! of the rows of that date and pair known by then, the one known last. Rows are only
//! added, so a reading of a past day does not change when later rows come.
//!
//! The source is the JSON behind GMO's public swap calendar page
//! (`/api/v1/fx/master/getAllSwapListByDate?date=YYYYMMDD`), not a documented API: what it
//! answers is read by [`gmo_answer`]; fetching it is the CLI's (`quantsdig fetch-fx-swaps`).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::Date;

/// GMO's product ids of the pairs of its 外国為替FX (the table of its swap calendar page,
/// 2026-12-06), with the pair as [`crate::FX_PAIRS`] spells a pair.
pub const GMO_FX_PRODUCTS: [(u64, &str); 21] = [
    (100001, "USD_JPY"),
    (100002, "EUR_JPY"),
    (100003, "GBP_JPY"),
    (100004, "AUD_JPY"),
    (100005, "NZD_JPY"),
    (100006, "CAD_JPY"),
    (100007, "CHF_JPY"),
    (100008, "EUR_USD"),
    (100009, "TRY_JPY"),
    (100010, "ZAR_JPY"),
    (100011, "MXN_JPY"),
    (100012, "GBP_USD"),
    (100013, "AUD_USD"),
    (100014, "NZD_USD"),
    (100015, "HUF_JPY"),
    (100016, "SEK_JPY"),
    (100017, "EUR_GBP"),
    (100018, "AUD_NZD"),
    (100019, "AUD_CAD"),
    (100020, "NZD_CAD"),
    (100021, "NOK_SEK"),
];

const HEADER: &str = "date,pair,sell,buy,days,known";

/// One row of the file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SwapRow {
    /// The day (JST) the swap is for.
    pub date: Date,
    /// Yen per 10,000 units for a sold position.
    pub sell: f64,
    /// Yen per 10,000 units for a bought position.
    pub buy: f64,
    /// The days the swap counts (0 on a day that grants none).
    pub days: u32,
    /// The first day (UTC) the row may be read.
    pub known: Date,
}

/// A swap the source told: the pair, the day and the three numbers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SwapTold {
    pub pair: &'static str,
    pub date: Date,
    pub sell: f64,
    pub buy: f64,
    pub days: u32,
}

/// What [`gmo_answer`] read of one answer.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct GmoDay {
    /// The swaps of the pairs of [`GMO_FX_PRODUCTS`].
    pub told: Vec<SwapTold>,
    /// The entries of a product id not in [`GMO_FX_PRODUCTS`] (not kept).
    pub unknown_products: usize,
}

/// What an addition did.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SwapsAdded {
    /// The rows added, per pair.
    pub added: BTreeMap<&'static str, usize>,
    /// The swaps given that the file already told (the same numbers for the same day).
    pub already: usize,
}

/// The swaps of a data root.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct FxSwaps {
    /// Per pair, the rows by date and then by the day known.
    rows: BTreeMap<&'static str, Vec<SwapRow>>,
}

impl FxSwaps {
    /// The file of `data_root`.
    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join("series").join("fx_swap.csv")
    }

    /// The swaps of `data_root`; none when the file is not there.
    pub fn open(data_root: &Path) -> io::Result<FxSwaps> {
        match crate::fsys::read_replaced_to_string(&FxSwaps::path(data_root)) {
            Ok(text) => FxSwaps::parse(&text)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(FxSwaps::default()),
            Err(error) => Err(error),
        }
    }

    /// The file's text as swaps. The heading must be the file's own; any row that cannot be
    /// read makes the whole file unread.
    pub fn parse(text: &str) -> Result<FxSwaps, String> {
        let mut lines = text.lines();
        match lines
            .next()
            .map(|line| line.trim_start_matches('\u{feff}').trim())
        {
            None | Some("") => return Ok(FxSwaps::default()),
            Some(HEADER) => {}
            Some(other) => {
                return Err(format!(
                    "fx_swap.csv の見出しが {HEADER} ではありません（{}）",
                    cut(other)
                ));
            }
        }
        let mut swaps = FxSwaps::default();
        for (number, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = || format!("fx_swap.csv の {} 行目が読めません", number + 2);
            let cells: Vec<&str> = line.split(',').map(str::trim).collect();
            let [date, pair, sell, buy, days, known] = cells[..] else {
                return Err(bad());
            };
            let pair = pair_of(pair).ok_or_else(bad)?;
            let row = SwapRow {
                date: Date::parse(date).ok_or_else(bad)?,
                sell: number_of(sell).ok_or_else(bad)?,
                buy: number_of(buy).ok_or_else(bad)?,
                days: days.parse().map_err(|_| bad())?,
                known: Date::parse(known).ok_or_else(bad)?,
            };
            swaps.rows.entry(pair).or_default().push(row);
        }
        swaps.index();
        Ok(swaps)
    }

    /// The file's text.
    pub fn text(&self) -> String {
        let mut text = format!("{HEADER}\n");
        for (pair, rows) in &self.rows {
            for row in rows {
                text.push_str(&format!(
                    "{},{pair},{},{},{},{}\n",
                    row.date, row.sell, row.buy, row.days, row.known
                ));
            }
        }
        text
    }

    /// Writes the file of `data_root` whole (beside it, then renamed onto it).
    pub fn write(&self, data_root: &Path) -> io::Result<()> {
        let path = FxSwaps::path(data_root);
        std::fs::create_dir_all(path.parent().expect("a file in series/"))?;
        crate::store::write_atomically(&path, self.text().as_bytes())
    }

    /// Adds the swaps of `told` the file does not tell yet: a swap whose numbers are those of
    /// the row of the same day and pair known last is skipped. A row added is known from
    /// `known`. When `known` is `None` (the past years' first addition) a row is known from
    /// the day before its own date, the day GMO tells a day's planned amount at the latest,
    /// so that a bar of that date in Japan reads it; such a row is added only where the file
    /// has no row of that day and pair to read by then (what was fetched at the time stays
    /// what is read).
    pub fn add(&mut self, told: &[SwapTold], known: Option<Date>) -> SwapsAdded {
        let mut added = SwapsAdded::default();
        for swap in told {
            let kept = self.rows.entry(swap.pair).or_default();
            let Some(known) = known else {
                let before = Date(swap.date.0 - 1);
                if kept
                    .iter()
                    .any(|row| row.date == swap.date && row.known <= before)
                {
                    added.already += 1;
                } else {
                    kept.push(SwapRow {
                        date: swap.date,
                        sell: swap.sell,
                        buy: swap.buy,
                        days: swap.days,
                        known: before,
                    });
                    *added.added.entry(swap.pair).or_default() += 1;
                }
                continue;
            };
            let last = kept
                .iter()
                .filter(|row| row.date == swap.date)
                .max_by_key(|row| row.known);
            if last.is_some_and(|row| {
                row.sell.to_bits() == swap.sell.to_bits()
                    && row.buy.to_bits() == swap.buy.to_bits()
                    && row.days == swap.days
            }) {
                added.already += 1;
                continue;
            }
            // A day's rows keep the order of their days known (a later row is never known
            // before an earlier one of the same day).
            let known = last.map_or(known, |row| known.max(row.known));
            kept.push(SwapRow {
                date: swap.date,
                sell: swap.sell,
                buy: swap.buy,
                days: swap.days,
                known,
            });
            *added.added.entry(swap.pair).or_default() += 1;
        }
        self.rows.retain(|_, rows| !rows.is_empty());
        self.index();
        added
    }

    /// The swap of `pair` for the day `date` a reader at `day` (UTC) reads: of the rows of
    /// that date known by `day`, the one known last. `None`: no such row is known yet.
    pub fn at(&self, pair: &str, date: Date, day: Date) -> Option<SwapRow> {
        let rows = self.rows.get(pair)?;
        let from = rows.partition_point(|row| row.date < date);
        rows[from..]
            .iter()
            .take_while(|row| row.date == date)
            .filter(|row| row.known <= day)
            .last()
            .copied()
    }

    /// Per pair that has rows, the first and the latest date a row tells of.
    pub fn span(&self) -> Vec<(&'static str, Date, Date)> {
        self.rows
            .iter()
            .filter_map(|(pair, rows)| Some((*pair, rows.first()?.date, rows.last()?.date)))
            .collect()
    }

    /// The rows of `pair`, by date and then by the day known.
    pub fn rows(&self, pair: &str) -> &[SwapRow] {
        self.rows.get(pair).map_or(&[], Vec::as_slice)
    }

    fn index(&mut self) {
        for rows in self.rows.values_mut() {
            rows.sort_by_key(|row| (row.date, row.known));
        }
    }
}

/// Reads one answer of GMO's `getAllSwapListByDate`: `{"status":0,"data":[{"productId",
/// "swapDate" (YYYYMMDD, a number), "swapSell", "swapBuy" (numbers as strings), "swapDays"}]}`.
/// An answer of another shape, a status other than 0, or an entry that cannot be read is an
/// error (a code, never a value); entries of a product id GMO did not have on 2026-12-06 are
/// counted and left.
pub fn gmo_answer(body: &[u8]) -> Result<GmoDay, &'static str> {
    let value: Value = serde_json::from_slice(body).map_err(|_| "NOT_JSON")?;
    if value.get("status").and_then(Value::as_i64) != Some(0) {
        return Err("STATUS");
    }
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or("NO_DATA")?;
    let mut day = GmoDay::default();
    for entry in entries {
        let product = entry
            .get("productId")
            .and_then(Value::as_u64)
            .ok_or("ENTRY")?;
        let Some((_, pair)) = GMO_FX_PRODUCTS.iter().find(|(id, _)| *id == product) else {
            day.unknown_products += 1;
            continue;
        };
        let date = entry
            .get("swapDate")
            .and_then(Value::as_u64)
            .and_then(|ymd| {
                Date::from_ymd(
                    i32::try_from(ymd / 10_000).ok()?,
                    (ymd / 100 % 100) as u32,
                    (ymd % 100) as u32,
                )
            })
            .ok_or("ENTRY")?;
        let number = |key: &str| match entry.get(key) {
            Some(Value::String(text)) => number_of(text.trim()),
            Some(Value::Number(number)) => number.as_f64().filter(|n| n.is_finite()),
            _ => None,
        };
        day.told.push(SwapTold {
            pair,
            date,
            sell: number("swapSell").ok_or("ENTRY")?,
            buy: number("swapBuy").ok_or("ENTRY")?,
            days: entry
                .get("swapDays")
                .and_then(Value::as_u64)
                .and_then(|days| u32::try_from(days).ok())
                .ok_or("ENTRY")?,
        });
    }
    Ok(day)
}

fn pair_of(name: &str) -> Option<&'static str> {
    GMO_FX_PRODUCTS
        .iter()
        .find_map(|(_, pair)| (*pair == name).then_some(*pair))
}

/// A finite number.
fn number_of(cell: &str) -> Option<f64> {
    cell.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// The beginning of a line, for a message.
fn cut(line: &str) -> String {
    line.chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every number here is made up; none is GMO's.

    fn day(text: &str) -> Date {
        Date::parse(text).expect("a date")
    }

    fn told(pair: &'static str, date: &str, sell: f64, buy: f64, days: u32) -> SwapTold {
        SwapTold {
            pair,
            date: day(date),
            sell,
            buy,
            days,
        }
    }

    #[test]
    fn a_swap_is_read_from_the_day_it_is_known_and_a_changed_one_from_its_own_day() {
        let mut swaps = FxSwaps::default();
        let first = swaps.add(
            &[told("USD_JPY", "2030-01-08", -11.0, 7.5, 1)],
            Some(day("2030-01-06")),
        );
        assert_eq!(first.added.get("USD_JPY"), Some(&1));
        assert_eq!(
            swaps.at("USD_JPY", day("2030-01-08"), day("2030-01-05")),
            None
        );
        let planned = swaps
            .at("USD_JPY", day("2030-01-08"), day("2030-01-06"))
            .expect("known");
        assert_eq!((planned.sell, planned.buy, planned.days), (-11.0, 7.5, 1));
        // The same numbers again: nothing added.
        let again = swaps.add(
            &[told("USD_JPY", "2030-01-08", -11.0, 7.5, 1)],
            Some(day("2030-01-07")),
        );
        assert_eq!((again.added.len(), again.already), (0, 1));
        // The planned amount changed: a new row, read from its own day on.
        let changed = swaps.add(
            &[told("USD_JPY", "2030-01-08", -12.0, 8.0, 1)],
            Some(day("2030-01-09")),
        );
        assert_eq!(changed.added.get("USD_JPY"), Some(&1));
        let before = swaps.at("USD_JPY", day("2030-01-08"), day("2030-01-08"));
        assert_eq!(before.map(|row| row.buy), Some(7.5));
        let after = swaps.at("USD_JPY", day("2030-01-08"), day("2030-01-09"));
        assert_eq!(after.map(|row| row.buy), Some(8.0));
        assert_eq!(
            swaps.at("USD_JPY", day("2030-01-07"), day("2030-02-01")),
            None
        );
        assert_eq!(
            swaps.at("EUR_JPY", day("2030-01-08"), day("2030-02-01")),
            None
        );
        assert_eq!(swaps.rows("USD_JPY").len(), 2);
    }

    #[test]
    fn the_past_years_are_known_from_the_day_before_each_date() {
        let mut swaps = FxSwaps::default();
        swaps.add(
            &[
                told("EUR_USD", "2030-03-02", 1.0, -2.0, 3),
                told("EUR_USD", "2030-03-01", 1.0, -2.0, 0),
            ],
            None,
        );
        let rows = swaps.rows("EUR_USD");
        assert_eq!(rows[0].date, day("2030-03-01"));
        assert_eq!(rows[0].known, day("2030-02-28"));
        assert_eq!(rows[1].known, day("2030-03-01"));
        // A bar of that date in Japan begins on the day before in UTC, and reads it.
        let read = swaps.at("EUR_USD", day("2030-03-01"), day("2030-02-28"));
        assert_eq!(read.map(|row| row.days), Some(0));
        assert_eq!(
            swaps.span(),
            vec![("EUR_USD", day("2030-03-01"), day("2030-03-02"))]
        );
    }

    #[test]
    fn the_past_years_fill_only_the_days_nothing_is_read_for_by_the_day_before() {
        let mut swaps = FxSwaps::default();
        // 01-08 was fetched at the time (known 01-06); 01-09 only after it (known 01-10).
        swaps.add(
            &[told("USD_JPY", "2030-01-08", -11.0, 7.5, 1)],
            Some(day("2030-01-06")),
        );
        swaps.add(
            &[told("USD_JPY", "2030-01-09", -11.0, 7.5, 1)],
            Some(day("2030-01-10")),
        );
        let added = swaps.add(
            &[
                told("USD_JPY", "2030-01-08", -12.0, 8.0, 1),
                told("USD_JPY", "2030-01-09", -11.0, 7.5, 1),
            ],
            None,
        );
        assert_eq!((added.added.get("USD_JPY"), added.already), (Some(&1), 1));
        // What was fetched at the time stays what is read.
        let kept = swaps.at("USD_JPY", day("2030-01-08"), day("2030-01-07"));
        assert_eq!(kept.map(|row| row.buy), Some(7.5));
        // The day read too late for its own bars is now read from the day before it.
        let filled = swaps.at("USD_JPY", day("2030-01-09"), day("2030-01-08"));
        assert_eq!(filled.map(|row| row.known), Some(day("2030-01-08")));
        // The same again adds nothing.
        let again = swaps.add(&[told("USD_JPY", "2030-01-09", -11.0, 7.5, 1)], None);
        assert_eq!((again.added.len(), again.already), (0, 1));
    }

    #[test]
    fn the_file_is_read_back_as_it_was_written() {
        let mut swaps = FxSwaps::default();
        swaps.add(
            &[
                told("ZAR_JPY", "2030-01-08", -0.25, 0.125, 1),
                told("USD_JPY", "2030-01-08", -110.0, 75.0, 3),
            ],
            Some(day("2030-01-06")),
        );
        let text = swaps.text();
        assert!(text.starts_with("date,pair,sell,buy,days,known\n"));
        assert_eq!(FxSwaps::parse(&text), Ok(swaps));
        assert_eq!(FxSwaps::parse(""), Ok(FxSwaps::default()));
    }

    #[test]
    fn a_file_with_another_heading_or_a_bad_row_is_not_read() {
        assert!(FxSwaps::parse("date,pair,sell,buy\n").is_err());
        let good = "date,pair,sell,buy,days,known\n2030-01-08,USD_JPY,-1,1,1,2030-01-06\n";
        assert!(FxSwaps::parse(good).is_ok());
        for bad in [
            "2030-01-08,XXX_JPY,-1,1,1,2030-01-06",
            "2030-01-08,USD_JPY,x,1,1,2030-01-06",
            "2030-01-08,USD_JPY,-1,1,-1,2030-01-06",
            "2030-01-08,USD_JPY,-1,1,1",
            "2030-13-08,USD_JPY,-1,1,1,2030-01-06",
            "2030-01-08,USD_JPY,NaN,1,1,2030-01-06",
        ] {
            let text = format!("{good}{bad}\n");
            assert!(FxSwaps::parse(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_answer_of_gmo_is_read_and_an_unknown_product_is_counted() {
        let body = br#"{"status":0,"messages":[],"data":[
            {"productId":100001,"swapDate":20300108,"swapSell":"-11","swapBuy":"7.5","swapDays":1},
            {"productId":100021,"swapDate":20300108,"swapSell":"0.5","swapBuy":"-1","swapDays":1},
            {"productId":100999,"swapDate":20300108,"swapSell":"1","swapBuy":"1","swapDays":1}
        ],"responsetime":"2030-01-07T00:00:00.000Z"}"#;
        let read = gmo_answer(body).expect("read");
        assert_eq!(read.unknown_products, 1);
        assert_eq!(
            read.told,
            vec![
                told("USD_JPY", "2030-01-08", -11.0, 7.5, 1),
                told("NOK_SEK", "2030-01-08", 0.5, -1.0, 1),
            ]
        );
        let empty = gmo_answer(br#"{"status":0,"data":[]}"#).expect("read");
        assert!(empty.told.is_empty());
    }

    #[test]
    fn an_answer_of_another_shape_is_an_error() {
        assert_eq!(gmo_answer(b"<html>"), Err("NOT_JSON"));
        assert_eq!(gmo_answer(br#"{"status":5,"data":[]}"#), Err("STATUS"));
        assert_eq!(gmo_answer(br#"{"status":0}"#), Err("NO_DATA"));
        for entry in [
            r#"{"productId":100001,"swapDate":20301308,"swapSell":"1","swapBuy":"1","swapDays":1}"#,
            r#"{"productId":100001,"swapDate":20300108,"swapSell":"x","swapBuy":"1","swapDays":1}"#,
            r#"{"productId":100001,"swapDate":20300108,"swapSell":"1","swapDays":1}"#,
            r#"{"productId":100001,"swapDate":20300108,"swapSell":"1","swapBuy":"1","swapDays":-1}"#,
            r#"{"swapDate":20300108,"swapSell":"1","swapBuy":"1","swapDays":1}"#,
        ] {
            let body = format!(r#"{{"status":0,"data":[{entry}]}}"#);
            assert_eq!(gmo_answer(body.as_bytes()), Err("ENTRY"), "{entry}");
        }
    }
}
