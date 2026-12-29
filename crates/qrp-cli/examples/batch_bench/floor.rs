//! The hand-written floor of the Strategy cases (design §8, docs/spec/verification.md
//! §3.5.1): the least work a single thread does to produce what a case produces, written
//! for this bench's synthetic Data Plane only (every instrument has a price row, a factor
//! row and one classification row on every session; anything else panics).
//!
//! It goes through the period in the blocks of the area's layout (the evaluation's time
//! windows) and in each block, in this order and each timed on its own:
//!
//! - `read`: the close of every cell, once, copied lane-major into the block's array (the
//!   open and the factor are looked up in the day loop for the orders and holdings only).
//! - `population`: the `classification` column and the universe and candidate rules per
//!   cell (the `qualification.bin` bytes and the Entry's admission).
//! - `nodes`: every distinct node once per cell: per distinct Exit its `pct_change` /
//!   `difference` and comparison, and per distinct `$Day` the Entry's `wilder_mean`,
//!   `100*`, `rolling_mean(3)` and `linear_score` in one pass per instrument for up to
//!   [`GROUP`] `$Day`s at once (independent recurrences side by side), values and reason
//!   bytes exactly as the area holds them.
//! - `write`: the role files and `qualification.bin` of the distinct roles, written once in
//!   the area's layout (a set that shares a role with another links it).
//! - `day_loop`: per set, every cell's decision byte and score laid out by day in one pass
//!   per instrument over the block's role cells (in memory), then per day a minimal engine:
//!   the day's decision row (written as `decisions.bin` is), its candidates (Entry at or
//!   above the threshold) sorted by score, the held instruments' Exits, fills at the next
//!   open (SELLs, then the BUYs in order with the cash left), and one valuation.
//!
//! The role files and `qualification.bin` it writes are the case's own bytes: the summary
//! compares their SHA-256 with the case's area (`floor_same_files`), so the floor does not
//! do less than the product must.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use qrp_data::{BarColumns, ClassificationColumns, Date, FactorColumns, View, month_windows};
use serde_json::{Value, json};

/// One Exit of the bench (`EXITS`): `pct_change` or `difference` of the close over `n`
/// sessions, compared with `threshold`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ExitRule {
    pub pct: bool,
    pub n: usize,
    pub greater: bool,
    pub threshold: f64,
}

/// The rules of `EXITS`, in its order.
pub const EXIT_RULES: [ExitRule; 5] = [
    ExitRule {
        pct: true,
        n: 1,
        greater: false,
        threshold: -0.02,
    },
    ExitRule {
        pct: true,
        n: 1,
        greater: false,
        threshold: -0.03,
    },
    ExitRule {
        pct: true,
        n: 2,
        greater: false,
        threshold: -0.02,
    },
    ExitRule {
        pct: false,
        n: 1,
        greater: false,
        threshold: -5.0,
    },
    ExitRule {
        pct: true,
        n: 1,
        greater: true,
        threshold: 0.05,
    },
];

/// The reason bytes of the area (`Reason::ALL` position + 1).
const INCOMPLETE_WINDOW: u8 = 3;
const INCOMPLETE_PREFIX: u8 = 4;
const OUTSIDE_PRIMARY_MEMBERSHIP: u8 = 12;
/// `qualification.bin` bytes (`QUALIFICATIONS` positions).
const UNIT_RULE_OUTSIDE: u8 = 2;
const UNSUPPORTED_RULE: u8 = 3;
const CODE_MISMATCH: u8 = 4;
const PRICE_UNAVAILABLE: u8 = 5;
const OVER_BUDGET: u8 = 7;
const QUALIFIED: u8 = 8;
/// Decision bytes (`Outcome`).
const CANDIDATE: u8 = 1;
const NOT_QUALIFIED: u8 = 2;
const ENTRY_BELOW: u8 = 6;
const ENTRY_UNAVAILABLE: u8 = 7;
const EXIT_MATCHED: u8 = 8;
const EXIT_SELL: u8 = 9;
const HELD: u8 = 0x80;

const BUDGET: f64 = 10_000_000.0;
const UNIT: f64 = 100.0;
const THRESHOLD: f64 = 0.4;
const COMMISSION: f64 = 0.001;
const SLIP: f64 = 5.0 / 10_000.0;

#[derive(Default, Clone, Copy)]
struct Times {
    read: Duration,
    population: Duration,
    nodes: Duration,
    write: Duration,
    day_loop: Duration,
}

/// Per instrument, the state a distinct `$Day`'s Entry carries to the next block.
#[derive(Clone, Copy, Default)]
struct EntryState {
    count: u64,
    total: f64,
    mean: f64,
    /// The last two `100*wilder_mean` cells (value, reason byte), newest last.
    tail: [(f64, u8); 2],
}

/// The most `$Day`s whose Entries one pass per instrument computes.
const GROUP: usize = 8;
/// A day-major decision byte's bit: the Exit holds.
const EXIT_BIT: u8 = 0x40;

/// One set's minimal engine.
struct Book {
    cash: f64,
    held: Vec<u64>,
    /// Held instruments, ascending.
    holdings: Vec<u32>,
    /// Pending orders: (instrument, is a BUY), SELLs first then BUYs in purchase order.
    pending: Vec<(u32, bool)>,
    decided: Vec<u8>,
    candidates: Vec<(f64, u32)>,
    decisions: BufWriter<File>,
    records: BufWriter<File>,
    fills: u64,
}

fn bytes_of(values: &[f64]) -> &[u8] {
    // SAFETY: f64 has no padding and every byte pattern is a valid u8; the area files are
    // little-endian, as this host is (checked in `run`).
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), values.len() * 8) }
}

fn common_code(code: &str) -> bool {
    let b = code.as_bytes();
    b.len() == 5
        && b[..4]
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
        && b[4] == b'0'
}

/// Instrument `i`'s row on grid day `day` in `selection` (dense: the rows are the days),
/// whose chunks' dates `dates` gives.
fn row_of<'v>(
    selection: &qrp_data::Selection<'v>,
    i: usize,
    day: i32,
    dates: impl Fn(&qrp_data::Chunk<'v>) -> &'v [i32],
) -> (qrp_data::Chunk<'v>, usize) {
    selection
        .chunks(i)
        .find_map(|chunk| {
            let k = dates(&chunk).binary_search(&day).ok()?;
            Some((chunk, k))
        })
        .expect("dense rows only")
}

/// Runs the floor of the sets `(Day, exit rule index)` over the request's period
/// (`sessions[2]..=last`, as the bench's request) and returns its phases (milliseconds).
pub fn run(view: &View, sessions: &[Date], sets: &[(usize, usize)], dir: &Path) -> Value {
    const {
        assert!(
            cfg!(target_endian = "little"),
            "the area files are little-endian"
        )
    };
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    let n = ids.len();
    let suffixes: Vec<&str> = ids
        .iter()
        .map(|id| id.strip_prefix("JP_").unwrap())
        .collect();
    // The grid starts at the Entry's `start` (the calendar's first session); the output at
    // the request's first day.
    let warmup = 2;
    let grid: Vec<i32> = sessions.iter().map(|d| d.0).collect();
    let output = &grid[warmup..];
    let months = view.window_months(n);
    let blocks = month_windows(output, months);
    let unit_rule_start = Date::from_ymd(2018, 10, 1).unwrap().0;
    let mut days: Vec<usize> = sets.iter().map(|s| s.0).collect();
    days.sort_unstable();
    days.dedup();
    let mut rules: Vec<usize> = sets.iter().map(|s| s.1).collect();
    rules.sort_unstable();
    rules.dedup();
    let create = |name: String| File::create(dir.join(name)).unwrap();
    let mut entry_files: Vec<(File, File)> = days
        .iter()
        .map(|p| {
            (
                create(format!("entry{p}.values")),
                create(format!("entry{p}.reasons")),
            )
        })
        .collect();
    let mut exit_files: Vec<(File, File)> = rules
        .iter()
        .map(|r| {
            (
                create(format!("exit{r}.values")),
                create(format!("exit{r}.reasons")),
            )
        })
        .collect();
    let mut qualification_file = create("qualification.bin".into());
    let mut books: Vec<Book> = (0..sets.len())
        .map(|k| Book {
            cash: 10_000_000.0,
            held: vec![0; n],
            holdings: Vec::new(),
            pending: Vec::new(),
            decided: vec![0; n],
            candidates: Vec::with_capacity(n),
            decisions: BufWriter::new(create(format!("decisions{k}.bin"))),
            records: BufWriter::new(create(format!("equity{k}.ndjson"))),
            fills: 0,
        })
        .collect();
    let mut states = vec![EntryState::default(); days.len() * n];
    // Per instrument: the closes of the last two grid days before the block.
    let mut last_closes = vec![[f64::NAN; 2]; n];
    let mut times = Times::default();
    let mut close = Vec::new();
    let (mut universe, mut qualified) = (Vec::new(), Vec::new());
    let mut entries: Vec<(Vec<f64>, Vec<u8>)> = vec![Default::default(); GROUP];
    let mut exits: Vec<(Vec<f64>, Vec<u8>)> = vec![Default::default(); rules.len()];
    let (mut base, mut scores) = (Vec::new(), Vec::new());
    let mut checksum = 0.0;
    for (b, block) in blocks.iter().enumerate() {
        // The block's grid days: the warm-up days belong to the first block.
        let g0 = if b == 0 { 0 } else { warmup + block.start };
        let g1 = warmup + block.end;
        let skip = warmup + block.start - g0;
        let (gd, od) = (g1 - g0, block.len());
        let (from, to) = (Date(grid[g0]), Date(grid[g1 - 1]));
        let block_days = &grid[g0..g1];

        let started = Instant::now();
        let market = view.daily_market(&ids, from, to);
        close.resize(n * gd, 0.0);
        for i in 0..n {
            let mut t = 0;
            for chunk in market.chunks(i) {
                let bars = BarColumns::new(&chunk);
                let k = bars.session_dates.len();
                assert_eq!(bars.session_dates, &block_days[t..t + k], "dense rows only");
                close[i * gd + t..i * gd + t + k].copy_from_slice(bars.close);
                t += k;
            }
            assert_eq!(t, gd, "dense rows only");
        }
        times.read += started.elapsed();

        let started = Instant::now();
        let classification = view.classification(&ids, Date(output[block.start]), to);
        universe.resize(n * od, false);
        qualified.resize(n * od, 0);
        for i in 0..n {
            let mut t = 0;
            for chunk in classification.chunks(i) {
                let columns = ClassificationColumns::new(&chunk);
                for row in 0..chunk.len() {
                    let day = columns.effective_from[row];
                    assert_eq!(day, output[block.start + t], "one row per session only");
                    let price = close[i * gd + skip + t];
                    let code = columns.code.get(row).unwrap_or_default();
                    let byte =
                        if !common_code(code) || columns.product_category.get(row) != Some("011") {
                            UNSUPPORTED_RULE
                        } else if &code[..4] != suffixes[i] {
                            CODE_MISMATCH
                        } else if !(price.is_finite() && price > 0.0) {
                            PRICE_UNAVAILABLE
                        } else {
                            QUALIFIED
                        };
                    universe[i * od + t] = byte == QUALIFIED;
                    let required = price * UNIT;
                    assert!(
                        (required - BUDGET).abs() > 1e-9 * BUDGET.max(required),
                        "no price at the budget's edge"
                    );
                    qualified[i * od + t] = if byte != QUALIFIED {
                        byte
                    } else if day < unit_rule_start {
                        UNIT_RULE_OUTSIDE
                    } else if required <= BUDGET {
                        QUALIFIED
                    } else {
                        OVER_BUDGET
                    };
                    t += 1;
                }
            }
            assert_eq!(t, od, "one row per session only");
        }
        times.population += started.elapsed();

        // The Exits (shared by every set that has them).
        let started = Instant::now();
        for (e, &rule) in rules.iter().enumerate() {
            let ExitRule {
                pct,
                n: lag,
                greater,
                threshold,
            } = EXIT_RULES[rule];
            let (values, reasons) = &mut exits[e];
            values.resize(n * od, 0.0);
            reasons.resize(n * od, 0);
            for i in 0..n {
                let row = &close[i * gd..(i + 1) * gd];
                for t in 0..od {
                    let (g, at) = (g0 + skip + t, i * od + t);
                    if g < lag {
                        values[at] = f64::NAN;
                        reasons[at] = INCOMPLETE_WINDOW;
                        continue;
                    }
                    let x = row[skip + t];
                    let p = if skip + t >= lag {
                        row[skip + t - lag]
                    } else {
                        last_closes[i][2 + skip + t - lag]
                    };
                    let change = if pct { x / p - 1.0 } else { x - p };
                    values[at] = f64::from(if greater {
                        change > threshold
                    } else {
                        change < threshold
                    });
                    reasons[at] = 0;
                }
            }
        }
        times.nodes += started.elapsed();
        let started = Instant::now();
        for (e, (values, reasons)) in exits.iter().enumerate() {
            exit_files[e].0.write_all(bytes_of(values)).unwrap();
            exit_files[e].1.write_all(reasons).unwrap();
        }
        qualification_file.write_all(&qualified).unwrap();
        times.write += started.elapsed();

        let factors = view.daily_adjustment(&ids, from, to);
        for (g, group) in days.chunks(GROUP).enumerate() {
            let started = Instant::now();
            let m = group.len();
            for (values, reasons) in &mut entries[..m] {
                values.resize(n * od, 0.0);
                reasons.resize(n * od, 0);
            }
            let alphas: Vec<f64> = group.iter().map(|p| 1.0 / *p as f64).collect();
            let periods: Vec<u64> = group.iter().map(|p| *p as u64).collect();
            // Every `$Day` is seeded and its window complete from grid day `max + 1` on: the
            // Entry has no reason there but the universe's.
            let steady = (*group.iter().max().unwrap() + 1)
                .max(2)
                .saturating_sub(g0)
                .max(skip);
            let mut outs: Vec<(&mut [f64], &mut [u8])> = entries[..m]
                .iter_mut()
                .map(|(v, r)| (&mut v[..], &mut r[..]))
                .collect();
            let (mut keep, mut gain) = ([0.0; GROUP], [0.0; GROUP]);
            for d in 0..m {
                (keep[d], gain[d]) = (1.0 - alphas[d], alphas[d]);
            }
            for i in 0..n {
                let state = &mut states[(g * GROUP) * n + i * m..][..m];
                let row = &close[i * gd..(i + 1) * gd];
                for (t, &x) in row.iter().enumerate().take(steady.min(gd)) {
                    let g = g0 + t;
                    let at = (i * od + t).wrapping_sub(skip);
                    for (d, state) in state.iter_mut().enumerate() {
                        let p = periods[d];
                        state.count += 1;
                        state.total += x;
                        if state.count == p {
                            state.mean = state.total / p as f64;
                        } else if state.count > p {
                            state.mean = (1.0 - alphas[d]) * state.mean + alphas[d] * x;
                        }
                        let scaled = if state.count < p {
                            (f64::NAN, INCOMPLETE_PREFIX)
                        } else {
                            (100.0 * state.mean, 0)
                        };
                        let [a, b] = state.tail;
                        state.tail = [b, scaled];
                        if t < skip {
                            continue;
                        }
                        // No reason here is fatal, so the universe's admission replaces any.
                        let (v, r) = if !universe[at] {
                            (f64::NAN, OUTSIDE_PRIMARY_MEMBERSHIP)
                        } else if g < 2 || a.1 | b.1 | scaled.1 != 0 {
                            (f64::NAN, INCOMPLETE_WINDOW)
                        } else {
                            let mean = (a.0 + b.0 + scaled.0) / 3.0;
                            (((mean - 30.0) / (70.0 - 30.0)).clamp(0.0, 1.0), 0)
                        };
                        outs[d].0[at] = v;
                        outs[d].1[at] = r;
                    }
                }
                if steady >= gd {
                    continue;
                }
                // The steady days: the recurrences of the `$Day`s side by side.
                let (mut mean, mut older, mut newer) = ([0.0; GROUP], [0.0; GROUP], [0.0; GROUP]);
                for (d, state) in state.iter().enumerate() {
                    (mean[d], older[d], newer[d]) = (state.mean, state.tail[0].0, state.tail[1].0);
                }
                let mut values = [0.0; GROUP];
                for (t, &x) in row.iter().enumerate().skip(steady) {
                    let at = i * od + t - skip;
                    for d in 0..m {
                        mean[d] = keep[d] * mean[d] + gain[d] * x;
                        let scaled = 100.0 * mean[d];
                        let window = (older[d] + newer[d] + scaled) / 3.0;
                        (older[d], newer[d]) = (newer[d], scaled);
                        values[d] = ((window - 30.0) / (70.0 - 30.0)).clamp(0.0, 1.0);
                    }
                    let admitted = universe[at];
                    for (d, out) in outs.iter_mut().enumerate() {
                        (out.0[at], out.1[at]) = if admitted {
                            (values[d], 0)
                        } else {
                            (f64::NAN, OUTSIDE_PRIMARY_MEMBERSHIP)
                        };
                    }
                }
                for (d, state) in state.iter_mut().enumerate() {
                    state.count += (gd - steady) as u64;
                    state.mean = mean[d];
                    state.tail = [(older[d], 0), (newer[d], 0)];
                }
            }
            drop(outs);
            times.nodes += started.elapsed();
            let started = Instant::now();
            for (d, (values, reasons)) in entries[..m].iter().enumerate() {
                let files = &mut entry_files[g * GROUP + d];
                files.0.write_all(bytes_of(values)).unwrap();
                files.1.write_all(reasons).unwrap();
            }
            times.write += started.elapsed();

            let started = Instant::now();
            for (k, set) in sets.iter().enumerate() {
                let Some(d) = group.iter().position(|p| *p == set.0) else {
                    continue;
                };
                let (entry_v, entry_r) = &entries[d];
                let e = rules.binary_search(&set.1).unwrap();
                let (exit_v, exit_r) = &exits[e];
                // The decision bytes and scores by day, in one pass per instrument.
                base.resize(n * od, 0u8);
                scores.resize(n * od, 0.0);
                for i in 0..n {
                    for t in 0..od {
                        let at = i * od + t;
                        let exit = exit_r[at] == 0 && exit_v[at] != 0.0;
                        let score = entry_v[at];
                        let byte = if qualified[at] != QUALIFIED {
                            NOT_QUALIFIED
                        } else if entry_r[at] != 0 {
                            ENTRY_UNAVAILABLE
                        } else if score < THRESHOLD {
                            ENTRY_BELOW
                        } else if exit {
                            EXIT_MATCHED
                        } else {
                            CANDIDATE
                        };
                        base[t * n + i] = byte | if exit { EXIT_BIT } else { 0 };
                        scores[t * n + i] = score;
                    }
                }
                let book = &mut books[k];
                for t in 0..od {
                    let day = block_days[skip + t];
                    // The open: the factors of the held, the SELLs, then the BUYs with the
                    // cash left.
                    for &i in &book.holdings {
                        let (chunk, row) = row_of(&factors, i as usize, day, |c| {
                            FactorColumns::new(c).session_dates
                        });
                        let f = FactorColumns::new(&chunk).adjustment_factor.get(row);
                        if let Some(f) = f.filter(|f| *f != 1.0) {
                            book.held[i as usize] = (book.held[i as usize] as f64 / f) as u64;
                        }
                    }
                    for (i, buy) in std::mem::take(&mut book.pending) {
                        let (chunk, row) = row_of(&market, i as usize, day, |c| {
                            BarColumns::new(c).session_dates
                        });
                        let at_open = BarColumns::new(&chunk).open[row];
                        if buy {
                            let cost = at_open * (1.0 + SLIP) * UNIT * (1.0 + COMMISSION);
                            let lots = (book.cash / cost).floor();
                            if lots >= 1.0 {
                                book.cash -= lots * cost;
                                if book.held[i as usize] == 0 {
                                    let at = book.holdings.partition_point(|h| *h < i);
                                    book.holdings.insert(at, i);
                                }
                                book.held[i as usize] += lots as u64 * UNIT as u64;
                                book.fills += 1;
                            }
                        } else {
                            let quantity = std::mem::take(&mut book.held[i as usize]);
                            book.cash +=
                                quantity as f64 * at_open * (1.0 - SLIP) * (1.0 - COMMISSION);
                            book.holdings.retain(|h| *h != i);
                            book.fills += 1;
                        }
                    }
                    // The decision at the close.
                    let row = &base[t * n..(t + 1) * n];
                    book.candidates.clear();
                    for (i, (out, &byte)) in book.decided.iter_mut().zip(row).enumerate() {
                        *out = byte & !EXIT_BIT;
                        if *out == CANDIDATE {
                            book.candidates.push((scores[t * n + i], i as u32));
                        }
                    }
                    for &i in &book.holdings {
                        if row[i as usize] & EXIT_BIT != 0 {
                            book.decided[i as usize] = EXIT_SELL | HELD;
                            book.pending.push((i, false));
                        } else {
                            book.decided[i as usize] |= HELD;
                        }
                    }
                    book.candidates
                        .sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
                    // The cash buys the first candidates' lots only.
                    let mut cash = book.cash;
                    for &(_, i) in &book.candidates {
                        let price = close[i as usize * gd + skip + t];
                        let cost = price * UNIT * (1.0 + SLIP) * (1.0 + COMMISSION);
                        if cost > cash {
                            break;
                        }
                        cash -= cost * (cash / cost).floor();
                        book.pending.push((i, true));
                    }
                    let mut equity = book.cash;
                    for &i in &book.holdings {
                        equity += book.held[i as usize] as f64 * close[i as usize * gd + skip + t];
                    }
                    checksum += equity;
                    book.decisions.write_all(&book.decided).unwrap();
                    writeln!(
                        book.records,
                        r#"{{"as_of":"{}","cash":{},"equity":{equity}}}"#,
                        Date(day),
                        book.cash
                    )
                    .unwrap();
                }
            }
            times.day_loop += started.elapsed();
        }
        for i in 0..n {
            last_closes[i] = [close[i * gd + gd - 2], close[i * gd + gd - 1]];
        }
    }
    for book in &mut books {
        book.decisions.flush().unwrap();
        book.records.flush().unwrap();
    }
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let total = times.read + times.population + times.nodes + times.write + times.day_loop;
    json!({
        "read_ms": ms(times.read),
        "population_ms": ms(times.population),
        "nodes_ms": ms(times.nodes),
        "write_ms": ms(times.write),
        "day_loop_ms": ms(times.day_loop),
        "ms": ms(total),
        "fills": books.iter().map(|b| b.fills).collect::<Vec<_>>(),
        "checksum": checksum,
    })
}
