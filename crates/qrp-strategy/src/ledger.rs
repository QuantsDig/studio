//! The ledger invariant (A9 の 5③): the daily cash and shares rebuilt from the ledger alone
//! (the fills, the share conversions and the delisting settlements) equal what the engine
//! valued (`equity_curve.ndjson` and `holdings.ndjson`).
//!
//! ```text
//! cash(d)   = initial cash
//!           - Σ (fill.quantity × fill.price + fill.cost)      fills up to d (a SELL: quantity < 0)
//!           + Σ (conversion.cash_in_lieu - conversion.tax)    share conversions up to d
//!           + Σ (settlement.cash_in - settlement.tax)         delisting settlements up to d
//! shares(d) = Σ fill.quantity + Σ (quantity_after - quantity_before) - Σ settlement.quantity
//! equity(d) = cash(d) + Σ holding.market_value(d)
//! ```
//!
//! It only reads the area's files (one pass, a line at a time; memory is the instruments
//! held), so it runs on any completed area: a saved Preview, a Paper's or an operation's
//! area. It writes nothing. The report gives the largest differences and every share
//! mismatch; it holds no verdict, so the caller chooses what is too large.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::iter::Peekable;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::area::{
    ADJUSTMENTS, AdjustmentRow, EQUITY, EquityPoint, FILLS, FillRow, HOLDINGS, HoldingRow,
    PreviewArea, SettlementRow,
};

/// The most share mismatches the report lists (the count is always complete).
pub const LEDGER_MISMATCHES_LISTED: usize = 50;

/// The largest absolute difference between a recorded figure and the rebuilt one.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct LedgerDifference {
    /// The valuation (`as_of`) where it was largest; none without a valuation to compare.
    pub as_of: Option<String>,
    pub recorded: f64,
    pub rebuilt: f64,
    /// `recorded - rebuilt` at that valuation; its absolute value is the largest.
    pub difference: f64,
}

impl LedgerDifference {
    fn observe(&mut self, as_of: &str, recorded: f64, rebuilt: f64) {
        let difference = recorded - rebuilt;
        if self.as_of.is_none() || difference.abs() > self.difference.abs() {
            *self = LedgerDifference {
                as_of: Some(as_of.to_owned()),
                recorded,
                rebuilt,
                difference,
            };
        }
    }
}

/// A holding whose recorded shares are not the rebuilt ones (rebuilt or recorded 0: it is
/// missing on that side).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ShareMismatch {
    pub as_of: String,
    pub instrument_id: String,
    pub recorded: i64,
    pub rebuilt: i64,
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct LedgerReport {
    /// The valuations compared (the rows of the equity curve).
    pub valuations: u64,
    pub fills: u64,
    pub conversions: u64,
    pub settlements: u64,
    /// False when the area has no `holdings.ndjson` (a windowed run keeps the values only):
    /// the shares and the equity are then not compared, only the cash.
    pub holdings_checked: bool,
    /// The recorded cash against the rebuilt cash.
    pub cash: LedgerDifference,
    /// The recorded equity against the rebuilt cash plus the recorded market values.
    pub equity: LedgerDifference,
    /// A recorded market value against its recorded quantity × price.
    pub market_value: LedgerDifference,
    /// The holdings (at a valuation each) whose shares differ, counted all and listed from the first.
    pub mismatch_count: u64,
    pub mismatches: Vec<ShareMismatch>,
    /// The rebuilt cash after every record, against `result.final_cash` of the summary.
    pub final_cash: LedgerDifference,
}

/// A sum that keeps the low bits (Neumaier), so that the rebuilt cash is not off by the
/// order of a long run's additions.
#[derive(Clone, Copy, Default)]
struct Sum {
    sum: f64,
    carry: f64,
}

impl Sum {
    fn of(value: f64) -> Sum {
        Sum {
            sum: value,
            carry: 0.0,
        }
    }

    fn add(&mut self, value: f64) {
        let t = self.sum + value;
        self.carry += if self.sum.abs() >= value.abs() {
            (self.sum - t) + value
        } else {
            (value - t) + self.sum
        };
        self.sum = t;
    }

    fn get(self) -> f64 {
        self.sum + self.carry
    }
}

type Lines<T> = Peekable<Box<dyn Iterator<Item = io::Result<T>>>>;

/// The records of an NDJSON file in file order, `None` when the file does not exist.
fn lines<T: DeserializeOwned + 'static>(dir: &Path, name: &str) -> io::Result<Option<Lines<T>>> {
    let file = match File::open(dir.join(name)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let it: Box<dyn Iterator<Item = io::Result<T>>> =
        Box::new(BufReader::new(file).lines().map(|line| {
            let line = line?;
            serde_json::from_str(&line).map_err(io::Error::other)
        }));
    Ok(Some(it.peekable()))
}

fn peek<T>(stream: &mut Lines<T>) -> io::Result<Option<&T>> {
    if matches!(stream.peek(), Some(Err(_))) {
        return Err(match stream.next() {
            Some(Err(e)) => e,
            _ => unreachable!("peeked an error"),
        });
    }
    Ok(stream
        .peek()
        .map(|record| record.as_ref().expect("not an error")))
}

/// The ledger's records up to a valuation, applied to the running cash and shares.
struct Books {
    cash: Sum,
    shares: BTreeMap<String, i64>,
    /// Per held instrument, the acquisition cost of its shares (a moving average: a BUY adds its
    /// price × quantity and commission, a SELL or a settlement takes the average cost of the
    /// shares leaving, a conversion keeps the cost of the shares left).
    cost: BTreeMap<String, f64>,
}

impl Books {
    fn new(cash: f64) -> Books {
        Books {
            cash: Sum::of(cash),
            shares: BTreeMap::new(),
            cost: BTreeMap::new(),
        }
    }

    fn shares_of(&mut self, instrument_id: &str) -> &mut i64 {
        self.shares.entry(instrument_id.to_owned()).or_insert(0)
    }

    /// Takes `leaving` of the `held` shares of `instrument_id` out of its cost, at the average.
    fn take_cost(&mut self, instrument_id: &str, held: i64, leaving: i64) {
        if held <= 0 || leaving <= 0 {
            return;
        }
        if leaving >= held {
            self.cost.remove(instrument_id);
        } else if let Some(cost) = self.cost.get_mut(instrument_id) {
            *cost -= *cost * leaving as f64 / held as f64;
        }
    }

    fn fill(&mut self, fill: &FillRow) {
        self.cash
            .add(-(fill.quantity as f64 * fill.price + fill.cost));
        let held = *self.shares_of(&fill.instrument_id);
        if fill.quantity > 0 {
            *self.cost.entry(fill.instrument_id.clone()).or_insert(0.0) +=
                fill.quantity as f64 * fill.price + fill.cost;
        } else {
            self.take_cost(&fill.instrument_id, held, -fill.quantity);
        }
        *self.shares_of(&fill.instrument_id) += fill.quantity;
    }

    fn conversion(&mut self, row: &AdjustmentRow) {
        self.cash.add(row.cash_in_lieu - row.tax);
        // The cost stays with the shares; the fraction cut off and paid in cash takes its share
        // of it (`fraction` is in new shares: the old ones equal `after + fraction` of them).
        if row.fraction > 0.0 {
            let whole = row.quantity_after as f64 + row.fraction;
            if let Some(cost) = self.cost.get_mut(&row.instrument_id) {
                *cost -= *cost * row.fraction / whole;
            }
        }
        if row.quantity_after == 0 {
            self.cost.remove(&row.instrument_id);
        }
        *self.shares_of(&row.instrument_id) +=
            row.quantity_after as i64 - row.quantity_before as i64;
    }

    fn settlement(&mut self, row: &SettlementRow) {
        self.cash.add(row.cash_in - row.tax);
        let held = *self.shares_of(&row.instrument_id);
        self.take_cost(&row.instrument_id, held, row.quantity as i64);
        *self.shares_of(&row.instrument_id) -= row.quantity as i64;
    }

    /// The acquisition cost of everything held.
    fn held_cost(&self) -> f64 {
        let mut sum = Sum::default();
        for cost in self.cost.values() {
            sum.add(*cost);
        }
        sum.get()
    }
}

/// A point of the equity curve with the book: the assets without the unrealized gain.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct EquityBookPoint {
    pub as_of: String,
    pub cash: f64,
    pub equity: f64,
    /// Cash plus the acquisition cost of what is held (a moving average, commissions in the
    /// cost). A share conversion changes the shares, not the cost, so it changes the book by the
    /// cash in lieu of its fraction only. Absent when the area has no ledger to rebuild it from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book: Option<f64>,
}

impl PreviewArea {
    /// Rebuilds the daily cash and shares from the area's ledger and compares them with the
    /// valuations the engine recorded (see the module). Reads only.
    pub fn rebuild_ledger(&self) -> io::Result<LedgerReport> {
        let dir = self.dir();
        let summary = self.summary()?;
        let mut fills = lines::<FillRow>(dir, FILLS)?.ok_or_else(missing)?;
        let mut conversions = lines::<AdjustmentRow>(dir, ADJUSTMENTS)?.ok_or_else(missing)?;
        let curve = lines::<EquityPoint>(dir, EQUITY)?.ok_or_else(missing)?;
        let mut holdings = lines::<HoldingRow>(dir, HOLDINGS)?;
        let mut settlements = summary.settlements.iter().peekable();

        let mut report = LedgerReport {
            holdings_checked: holdings.is_some(),
            ..LedgerReport::default()
        };
        let mut books = Books::new(summary.result.initial_cash);
        let mut last_point = String::new();
        for point in curve {
            let point = point?;
            if point.as_of < last_point {
                return Err(io::Error::other(format!(
                    "the equity curve is not in time order at {}",
                    point.as_of
                )));
            }
            last_point.clone_from(&point.as_of);
            // Every record up to the valuation (a record at the same moment or earlier).
            while let Some(fill) = peek(&mut fills)? {
                if fill.fill_time > point.as_of {
                    break;
                }
                books.fill(fill);
                report.fills += 1;
                fills.next();
            }
            while let Some(row) = peek(&mut conversions)? {
                if row.effective_time > point.as_of {
                    break;
                }
                books.conversion(row);
                report.conversions += 1;
                conversions.next();
            }
            while let Some(row) = settlements.peek() {
                if row.effective_time > point.as_of {
                    break;
                }
                books.settlement(row);
                report.settlements += 1;
                settlements.next();
            }
            report.valuations += 1;
            report
                .cash
                .observe(&point.as_of, point.cash, books.cash.get());
            if let Some(holdings) = holdings.as_mut() {
                let mut recorded: BTreeMap<String, i64> = BTreeMap::new();
                let mut value = Sum::default();
                while let Some(row) = peek(holdings)? {
                    if row.as_of > point.as_of {
                        break;
                    }
                    let row = holdings.next().expect("peeked")?;
                    if row.as_of < point.as_of {
                        return Err(io::Error::other(format!(
                            "a holding at {} has no valuation",
                            row.as_of
                        )));
                    }
                    report.market_value.observe(
                        &row.as_of,
                        row.market_value,
                        row.quantity as f64 * row.price,
                    );
                    value.add(row.market_value);
                    recorded.insert(row.instrument_id, row.quantity as i64);
                }
                let mut cash = books.cash;
                cash.add(value.get());
                report
                    .equity
                    .observe(&point.as_of, point.equity, cash.get());
                for (id, &rebuilt) in &books.shares {
                    let recorded = recorded.get(id).copied().unwrap_or(0);
                    if recorded != rebuilt {
                        mismatch(&mut report, &point.as_of, id, recorded, rebuilt);
                    }
                }
                for (id, &recorded) in &recorded {
                    if !books.shares.contains_key(id) {
                        mismatch(&mut report, &point.as_of, id, recorded, 0);
                    }
                }
            }
            // A holding sold out stays at 0 in the books; drop it so that memory is the held.
            books.shares.retain(|_, shares| *shares != 0);
        }
        // Records after the last valuation (none in a completed area).
        while let Some(fill) = peek(&mut fills)? {
            books.fill(fill);
            report.fills += 1;
            fills.next();
        }
        while let Some(row) = peek(&mut conversions)? {
            books.conversion(row);
            report.conversions += 1;
            conversions.next();
        }
        for row in settlements {
            books.settlement(row);
            report.settlements += 1;
        }
        report
            .final_cash
            .observe(&last_point, summary.result.final_cash, books.cash.get());
        Ok(report)
    }
}

impl PreviewArea {
    /// The equity curve with the book at each point (see [`EquityBookPoint`]), rebuilt from the
    /// area's ledger alone: the fills, the share conversions and the delisting settlements up
    /// to each valuation. The stored files are not changed. An area without a ledger (its fills
    /// or conversions are not kept) gives the curve with no `book`.
    pub fn equity_curve_with_book(&self) -> io::Result<Vec<EquityBookPoint>> {
        let dir = self.dir();
        let curve = self.equity_curve()?;
        let plain = |curve: Vec<EquityPoint>| {
            curve
                .into_iter()
                .map(|p| EquityBookPoint {
                    as_of: p.as_of,
                    cash: p.cash,
                    equity: p.equity,
                    book: None,
                })
                .collect()
        };
        let (Some(mut fills), Some(mut conversions)) = (
            lines::<FillRow>(dir, FILLS)?,
            lines::<AdjustmentRow>(dir, ADJUSTMENTS)?,
        ) else {
            return Ok(plain(curve));
        };
        let summary = self.summary()?;
        let mut settlements = summary.settlements.iter().peekable();
        let mut books = Books::new(summary.result.initial_cash);
        let mut out = Vec::with_capacity(curve.len());
        for point in curve {
            while let Some(fill) = peek(&mut fills)? {
                if fill.fill_time > point.as_of {
                    break;
                }
                books.fill(fill);
                fills.next();
            }
            while let Some(row) = peek(&mut conversions)? {
                if row.effective_time > point.as_of {
                    break;
                }
                books.conversion(row);
                conversions.next();
            }
            while let Some(row) = settlements.peek() {
                if row.effective_time > point.as_of {
                    break;
                }
                books.settlement(row);
                settlements.next();
            }
            let book = point.cash + books.held_cost();
            out.push(EquityBookPoint {
                as_of: point.as_of,
                cash: point.cash,
                equity: point.equity,
                book: Some(book),
            });
        }
        Ok(out)
    }
}

fn mismatch(report: &mut LedgerReport, as_of: &str, id: &str, recorded: i64, rebuilt: i64) {
    report.mismatch_count += 1;
    if report.mismatches.len() < LEDGER_MISMATCHES_LISTED {
        report.mismatches.push(ShareMismatch {
            as_of: as_of.to_owned(),
            instrument_id: id.to_owned(),
            recorded,
            rebuilt,
        });
    }
}

fn missing() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "the area lacks a ledger file")
}
