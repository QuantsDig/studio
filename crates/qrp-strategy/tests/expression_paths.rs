//! One expression, every way a run is made (the expression-by-path test of the test review,
//! docs). Typed expressions are made by a seeded generator
//! (`common/exprgen.rs`) for the Exit, `exit_held` and `exit1` of a Strategy, over small made-up
//! worlds (one to three instruments, a day one of them has no row, a day nobody has a row), and
//! each Strategy is run
//!
//! - as a single Preview,
//! - in a sweep (`preview_sets`, with the other Strategies of its world),
//! - as a Paper Trading advanced to the last day at once,
//! - as an operation advanced to the last day at once, and day by day.
//!
//! What must hold, for every expression: no way panics; a refusal (a code) is the same refusal
//! in every way; and the ways that make the same run make the same fills. A failing Strategy is
//! cut down to the smallest that still fails and printed with the seed that makes it.
//!
//! `EXPR_SEED` (default 1), `EXPR_N` (the number of Strategies, default 160) and `EXPR_ONLY` (the
//! index of one Strategy, to run it alone) set what is run: `EXPR_N=200000` is the long form.

mod common;

use common::exprgen::*;
use common::*;
use qrp_data::Date;
use qrp_strategy::{
    AccountKind, Definition, OperationAccount, OperationDefinition, OperationStore, PreviewArea,
    PreviewSet, Progress, SettingsRecord, TradingDefinition, TradingStore, advance,
    advance_operation, preview_sets,
};
use serde_json::Map;
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};

const SETTINGS: SettingsRecord = SettingsRecord {
    target_gross_budget_jpy: 10_000_000,
    minimum_purchasable_lots: 1,
    withholding_tax: false,
    budget_follows_cash: false,
    max_positions: None,
    add_buy: None,
    reserve_ratio: None,
    position_budget: None,
    account_spec: None,
};

const CODES: [&str; 3] = ["13010", "13020", "13030"];
const SESSIONS: usize = 12;
/// The first day of every run: the days before it are the history the windows read.
const FIRST: usize = 3;

/// A made-up world: the rows of one to three instruments over twelve sessions.
#[derive(Clone, Debug)]
struct WorldSpec {
    seed: u64,
    instruments: usize,
    /// The second instrument has no row on two days.
    gaps: bool,
    /// Nobody has a row on this session.
    halt: Option<usize>,
}

impl WorldSpec {
    /// The world with the rows up to session `upto` only (the days a compute had reached).
    fn build_upto(&self, upto: usize) -> World {
        let mut w = World::new("2024-06-03", "2024-06-28");
        let mut r = Rng::new(self.seed);
        for (n, code) in CODES.iter().enumerate().take(self.instruments) {
            let mut close = 10.0 + n as f64;
            for k in 0..SESSIONS {
                let open = close;
                close = (close + (r.below(5) as f64 - 2.0) * 0.7).clamp(8.0, 16.0);
                let volume = [500.0, 1000.0, 2000.0, 3000.0, 4000.0][r.below(5)];
                let missing = self.halt == Some(k) || (self.gaps && n == 1 && (k == 5 || k == 8));
                if !missing && k <= upto {
                    w.row(code, k, open, close, Some(volume), Some(1.0));
                }
            }
            w.classify(code);
        }
        w.sessions.truncate(upto + 1);
        w
    }

    fn build(&self) -> World {
        self.build_upto(SESSIONS - 1)
    }
}

#[derive(Clone, Debug)]
struct Case {
    world: WorldSpec,
    entry: usize,
    /// A condition of the market that every candidate must meet.
    filter: Option<Cond>,
    /// `snapshot base = <price>` (read as `position.snap.base`).
    snapshot: Option<Price>,
    /// `track top = max(<price>) [when <condition>]` (read as `position.track.top`).
    track: Option<(Price, Option<Cond>)>,
    exit: Cond,
    held: Option<Cond>,
    exit1: Option<Cond>,
}

impl Case {
    /// A Strategy that declares a snapshot or a track reads it in its Exit or `exit1`, or the
    /// checker refuses it as unused: the reading is put in `exit_held`.
    fn reading_its_declarations(mut self, r: &mut Rng) -> Case {
        let mut reads = Vec::new();
        if self.snapshot.is_some() {
            reads.push(Price::Snapshot);
        }
        if self.track.is_some() {
            reads.push(Price::Track);
        }
        for price in reads {
            let term = Cond::Prices(Box::new(price), r.below(5), Box::new(Price::Close));
            self.held = Some(match self.held.take() {
                Some(held) if r.chance(2) => Cond::And(Box::new(term), Box::new(held)),
                Some(held) => Cond::Or(Box::new(term), Box::new(held)),
                None => term,
            });
        }
        self
    }

    fn definition(&self) -> Definition {
        let mut d = definition(ENTRIES[self.entry], &self.exit.render(), 0.5);
        d.filter = self.filter.as_ref().map(Cond::render);
        if let Some(price) = &self.snapshot {
            d.declarations
                .push_str(&format!("\nsnapshot base = {}", price.render()));
        }
        if let Some((price, when)) = &self.track {
            d.declarations
                .push_str(&format!("\ntrack top = max({})", price.render()));
            if let Some(when) = when {
                d.declarations.push_str(&format!(" when {}", when.render()));
            }
        }
        if let Some(held) = &self.held {
            // The held part follows the terms of the Exit that read the position.
            let own = d.exit_held.take();
            d.exit_held = Some(match own {
                Some(own) => format!("{own} | {}", held.render()),
                None => held.render(),
            });
        }
        d.exit1 = self.exit1.as_ref().map(Cond::render);
        d
    }

    fn describe(&self) -> String {
        let d = self.definition();
        format!(
            "{:?}\n    declarations: {}\n    filter:    {}\n    entry:     {}\n    exit:      {}\n    exit_held: {}\n    exit1:     {}",
            self.world,
            d.declarations.replace('\n', "; "),
            d.filter.as_deref().unwrap_or("-"),
            d.entry,
            d.exit,
            d.exit_held.as_deref().unwrap_or("-"),
            d.exit1.as_deref().unwrap_or("-")
        )
    }
}

fn make_world(r: &mut Rng, seed: u64) -> WorldSpec {
    WorldSpec {
        seed,
        instruments: 1 + r.below(3),
        gaps: r.chance(3),
        halt: r.chance(3).then(|| 4 + r.below(6)),
    }
}

fn make_case(r: &mut Rng, world: &WorldSpec) -> Case {
    let market = Reads {
        position: false,
        snapshot: false,
        track: false,
    };
    let snapshot = r.chance(4).then(|| price(r, 2, market));
    let track = r.chance(4).then(|| {
        (
            price(r, 2, market),
            r.chance(2).then(|| {
                cond(
                    r,
                    2,
                    Reads {
                        position: true,
                        ..market
                    },
                )
            }),
        )
    });
    let held = Reads {
        position: true,
        snapshot: snapshot.is_some(),
        track: track.is_some(),
    };
    Case {
        world: world.clone(),
        entry: r.below(ENTRIES.len()),
        filter: r.chance(5).then(|| cond(r, 2, market)),
        snapshot,
        track,
        exit: {
            let reads = if r.chance(4) { held } else { market };
            cond(r, 3, reads)
        },
        held: (!r.chance(4)).then(|| cond(r, 3, held)),
        exit1: r.chance(3).then(|| cond(r, 3, held)),
    }
    .reading_its_declarations(r)
}

/// What a way of running a Strategy gave.
#[derive(Clone, PartialEq, Debug)]
enum Outcome {
    /// `(session, signed quantity)` of the fills.
    Ran(Vec<(usize, i64)>),
    Refused(String),
    Panicked(String),
}

fn guarded(f: impl FnOnce() -> Result<Vec<(usize, i64)>, String>) -> Outcome {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(fills)) => Outcome::Ran(fills),
        Ok(Err(code)) => Outcome::Refused(code),
        Err(payload) => Outcome::Panicked(
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default(),
        ),
    }
}

fn fills_of(area: &PreviewArea, sessions: &[Date]) -> Vec<(usize, i64)> {
    area.fills()
        .unwrap()
        .into_iter()
        .map(|f| {
            let at = sessions
                .iter()
                .position(|d| f.fill_time.starts_with(&d.to_string()))
                .unwrap();
            (at, f.quantity)
        })
        .collect()
}

static REFUSED: std::sync::Mutex<std::collections::BTreeMap<String, usize>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
static RAN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static SOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Quiet;

impl Progress for Quiet {
    fn day(&mut self, _set: usize, _event: qrp_strategy::DayEvent<'_>) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }
}

fn saved(root: &std::path::Path, d: &Definition) -> (String, u32) {
    let saved = qrp_strategy::StrategyStore::new(root)
        .save(
            None,
            "形",
            &qrp_strategy::script::lift(d),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    (saved.strategy_id.clone(), saved.version)
}

fn paper_of(root: &std::path::Path, d: &Definition, from: Date) -> String {
    let (strategy_id, version) = saved(root, d);
    TradingStore::new(root)
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: strategy_id.clone(),
            version,
            parameters: Map::new(),
            from: from.to_string(),
            initial_cash: "100000".into(),
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SETTINGS,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap()
        .trading_id
}

fn operation_of(root: &std::path::Path, d: &Definition, from: Date) -> String {
    let (strategy_id, version) = saved(root, d);
    OperationStore::new(root)
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            name: None,
            strategy_id: strategy_id.clone(),
            version,
            parameters: Map::new(),
            from: from.to_string(),
            account: OperationAccount {
                kind: AccountKind::Virtual,
                account_id: None,
                initial_cash: "100000".into(),
            },
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SETTINGS,
            budget_jpy: "100000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap()
        .operation_id
}

/// Every way of running the Strategies of one world (the sweep runs them together).
/// Returns, per Strategy, what is wrong with it (`None` when all holds).
fn judge(cases: &[Case]) -> Vec<Option<String>> {
    let w = cases[0].world.build();
    let sessions = w.sessions[..SESSIONS].to_vec();
    let (_root, view) = w.open();
    let (first, last) = (sessions[FIRST], sessions[SESSIONS - 1]);
    let definitions: Vec<Definition> = cases.iter().map(Case::definition).collect();
    // The checker decides what is a Strategy at all: what it refuses is not run.
    let runnable: Vec<bool> = definitions
        .iter()
        .map(|d| {
            catch_unwind(AssertUnwindSafe(|| {
                let found = qrp_strategy::Strategy::check(d, &[]).diagnostics;
                if let Some(first) = found.first() {
                    *REFUSED
                        .lock()
                        .unwrap()
                        .entry(format!(
                            "checker {} {}",
                            first.diagnostic.code,
                            first
                                .diagnostic
                                .message
                                .chars()
                                .take(50)
                                .collect::<String>()
                        ))
                        .or_default() += 1;
                }
                found.is_empty()
            }))
            .unwrap_or(true)
        })
        .collect();

    let single: Vec<Outcome> = definitions
        .iter()
        .map(|d| {
            guarded(|| {
                try_run(&view, d, &request(first, last, "100000"))
                    .map(|run| fills_of(&run.read(), &sessions))
                    .map_err(|e| e.code.to_owned())
            })
        })
        .collect();

    // The sweep: the runnable ones together.
    let areas = tempfile::tempdir().unwrap();
    let parameters: [(&str, qrp_dsl::ParamValue); 0] = [];
    let paths: Vec<_> = (0..definitions.len())
        .map(|k| areas.path().join(k.to_string()))
        .collect();
    let at: Vec<usize> = (0..definitions.len()).filter(|k| runnable[*k]).collect();
    let sets: Vec<PreviewSet<'_>> = at
        .iter()
        .map(|&k| PreviewSet {
            definition: &definitions[k],
            parameters: &parameters,
            area: &paths[k],
        })
        .collect();
    let swept = catch_unwind(AssertUnwindSafe(|| {
        preview_sets(&view, &sets, &request(first, last, "100000"), &mut Quiet)
    }));

    cases
        .iter()
        .enumerate()
        .map(|(k, _)| {
            if !runnable[k] {
                return None;
            }
            let alone = &single[k];
            if let Outcome::Refused(code) = alone {
                *REFUSED
                    .lock()
                    .unwrap()
                    .entry(format!("run {code}"))
                    .or_default() += 1;
            }
            if let Outcome::Ran(fills) = alone {
                RAN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                SOLD.fetch_add(usize::from(fills.iter().any(|f| f.1 < 0)), std::sync::atomic::Ordering::Relaxed);
            }
            if let Outcome::Panicked(what) = alone {
                return Some(format!("a single Preview panics: {what}"));
            }
            // The sweep.
            match &swept {
                Err(_) => return Some("the sweep panics".to_owned()),
                Ok(results) => {
                    let n = at.iter().position(|&j| j == k).unwrap();
                    let got = match &results[n] {
                        Ok(_) => Outcome::Ran(fills_of(&PreviewArea::open(&paths[k]).unwrap(), &sessions)),
                        Err(e) => Outcome::Refused(e.code.to_owned()),
                    };
                    if &got != alone {
                        return Some(format!("the sweep differs from the single Preview: {got:?} / {alone:?}"));
                    }
                }
            }
            // A Paper Trading and an operation, at once and day by day.
            let d = &definitions[k];
            let at_once = tempfile::tempdir().unwrap();
            let trading = paper_of(at_once.path(), d, first);
            let operation = operation_of(at_once.path(), d, first);
            let now = format!("{last}T10:00:00Z");
            let (_r, full) = truncated(&cases[k].world, SESSIONS - 1);
            let paper = guarded(|| {
                advance(&full, at_once.path(), &trading, "build", &now)
                    .map_err(|e| e.code.to_owned())?;
                Ok(fills_of(
                    &PreviewArea::open(&TradingStore::new(at_once.path()).area(&trading)).unwrap(),
                    &sessions,
                ))
            });
            if let Outcome::Panicked(what) = &paper {
                return Some(format!("a Paper Trading panics: {what}"));
            }
            let oper = guarded(|| {
                advance_operation(&full, at_once.path(), &operation, "build", &now)
                    .map_err(|e| e.code.to_owned())?;
                Ok(fills_of(
                    &PreviewArea::open(&OperationStore::new(at_once.path()).area(&operation))
                        .unwrap(),
                    &sessions,
                ))
            });
            if let Outcome::Panicked(what) = &oper {
                return Some(format!("an operation panics: {what}"));
            }
            if paper != oper {
                return Some(format!("the Paper Trading differs from the operation: {paper:?} / {oper:?}"));
            }
            // A refusal is the Preview's refusal (the Paper Trading sizes its BUYs by its own
            // allocation, so the fills of the two are not compared).
            let refused = |o: &Outcome| match o {
                Outcome::Refused(code) => Some(code.clone()),
                _ => None,
            };
            if refused(&paper) != refused(alone) {
                return Some(format!(
                    "the Paper Trading and the Preview do not refuse alike: {paper:?} / {alone:?}"
                ));
            }
            // Day by day.
            let by_day = tempfile::tempdir().unwrap();
            let operation = operation_of(by_day.path(), d, first);
            let stepwise = guarded(|| {
                for upto in [FIRST + 2, FIRST + 5, SESSIONS - 1] {
                    // The world as it was on that day: the rows up to it.
                    let (_r3, view3) = truncated(&cases[k].world, upto);
                    let day = sessions[upto];
                    advance_operation(&view3, by_day.path(), &operation, "build", &format!("{day}T10:00:00Z"))
                        .map_err(|e| e.code.to_owned())?;
                }
                Ok(fills_of(
                    &PreviewArea::open(&OperationStore::new(by_day.path()).area(&operation)).unwrap(),
                    &sessions,
                ))
            });
            if let Outcome::Panicked(what) = &stepwise {
                return Some(format!("an operation advanced day by day panics: {what}"));
            }
            if stepwise != oper {
                return Some(format!("an operation day by day differs from one advanced at once: {stepwise:?} / {oper:?}"));
            }
            None
        })
        .collect()
}

fn truncated(spec: &WorldSpec, upto: usize) -> (tempfile::TempDir, qrp_data::View) {
    spec.build_upto(upto).open()
}

/// The smallest Strategy near `case` that fails in the same way (the text before the first `:`).
fn shrink(case: Case, kind: &str) -> Case {
    let same = |c: &Case| {
        judge(std::slice::from_ref(c))[0]
            .as_deref()
            .is_some_and(|why| why.split(':').next() == Some(kind))
    };
    let mut case = case;
    'again: loop {
        let mut candidates: Vec<Case> = Vec::new();
        let mut with = |f: &dyn Fn(&mut Case)| {
            let mut c = case.clone();
            f(&mut c);
            candidates.push(c);
        };
        if case.held.is_some() {
            with(&|c| c.held = None);
        }
        if case.exit1.is_some() {
            with(&|c| c.exit1 = None);
        }
        if case.filter.is_some() {
            with(&|c| c.filter = None);
        }
        if case.snapshot.is_some() {
            with(&|c| c.snapshot = None);
        }
        if case.track.is_some() {
            with(&|c| c.track = None);
        }
        if case.world.instruments > 1 {
            with(&|c| c.world.instruments = 1);
        }
        if case.world.gaps {
            with(&|c| c.world.gaps = false);
        }
        if case.world.halt.is_some() {
            with(&|c| c.world.halt = None);
        }
        if case.entry != 0 {
            with(&|c| c.entry = 0);
        }
        for smaller in case.exit.smaller() {
            let s = smaller.clone();
            with(&move |c| c.exit = s.clone());
        }
        for smaller in case.held.iter().flat_map(Cond::smaller) {
            let s = smaller.clone();
            with(&move |c| c.held = Some(s.clone()));
        }
        for smaller in case.exit1.iter().flat_map(Cond::smaller) {
            let s = smaller.clone();
            with(&move |c| c.exit1 = Some(s.clone()));
        }
        for candidate in candidates {
            if candidate.describe().len() < case.describe().len() && same(&candidate) {
                case = candidate;
                continue 'again;
            }
        }
        return case;
    }
}

#[test]
fn every_generated_strategy_runs_every_way_and_the_ways_agree() {
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("EXPR_SEED", 1), env("EXPR_N", 160) as usize);
    let only = std::env::var("EXPR_ONLY")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    std::panic::set_hook(Box::new(|_| {}));
    let mut r = Rng::new(seed);
    let (mut judged, mut failures) = (0, Vec::new());
    let mut index = 0;
    while index < count {
        // Four Strategies share a world (and a sweep).
        let world_seed = r.next() % 1_000_000;
        let world = make_world(&mut r, world_seed);
        let group: Vec<Case> = (0..4.min(count - index))
            .map(|_| make_case(&mut r, &world))
            .collect();
        let wanted = only.is_none_or(|n| (index..index + group.len()).contains(&n));
        if wanted {
            for (case, verdict) in group.iter().zip(judge(&group)) {
                judged += 1;
                if let Some(why) = verdict {
                    let kind = why.split(':').next().unwrap_or_default().to_owned();
                    let small = shrink(case.clone(), &kind);
                    failures.push(format!("{why}\n  smallest: {}", small.describe()));
                }
            }
        }
        index += group.len();
    }
    let _ = std::panic::take_hook();
    println!(
        "EXPR|seed={seed} strategies={count} judged={judged} ran={} sold_somewhere={} failures={}",
        RAN.load(std::sync::atomic::Ordering::Relaxed),
        SOLD.load(std::sync::atomic::Ordering::Relaxed),
        failures.len()
    );
    println!("EXPR|refused: {:?}", REFUSED.lock().unwrap());
    if only.is_none() {
        assert_eq!(judged, count, "every strategy is judged");
        let load =
            |a: &std::sync::atomic::AtomicUsize| a.load(std::sync::atomic::Ordering::Relaxed);
        enough(
            "paths",
            count,
            &[("ran", load(&RAN), 3), ("sold", load(&SOLD), 6)],
        );
    }
    assert!(
        failures.is_empty(),
        "EXPR_SEED={seed} EXPR_N={count}: {} failed\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// Values and today's judgement (the gaps of the first form, which compared the fills' days and
// quantities only, with no cost, and never ran the judgement).
// ---------------------------------------------------------------------------------------------

static VALUE_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static VALUE_FILLED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static VALUE_SOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

const COMMISSION: f64 = 0.001;
const SLIPPAGE_BPS: f64 = 10.0;

/// Everything a run wrote that a user reads as a value: each fill (day, instrument, quantity,
/// price, cost, tax, bit for bit) and each day's cash and equity.
fn facts_of(area: &PreviewArea) -> Vec<String> {
    let mut out = Vec::new();
    for f in area.fills().unwrap() {
        out.push(format!(
            "fill {} {} {} {:016x} {:016x} {:016x}",
            f.fill_time,
            f.instrument_id,
            f.quantity,
            f.price.to_bits(),
            f.cost.to_bits(),
            f.tax.to_bits()
        ));
    }
    for e in area.equity_curve().unwrap() {
        out.push(format!(
            "equity {} {:016x} {:016x}",
            e.as_of,
            e.cash.to_bits(),
            e.equity.to_bits()
        ));
    }
    out
}

/// The request an operation makes of its Preview, with the costs of the test.
fn operation_request(from: Date, to: Date) -> qrp_strategy::PreviewRequest {
    qrp_strategy::PreviewRequest {
        holding: SETTINGS.holding(),
        from,
        to,
        initial_cash: "100000".parse().unwrap(),
        costs: qrp_engine::Costs {
            commission_rate: COMMISSION,
            slippage_bps: SLIPPAGE_BPS,
            withholding_tax: SETTINGS.withholding_tax,
        },
        settings: SETTINGS.into(),
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: Default::default(),
        record_volume: false,
    }
}

fn paper_costed(root: &std::path::Path, d: &Definition, from: Date) -> String {
    let (strategy_id, version) = saved(root, d);
    TradingStore::new(root)
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: strategy_id.clone(),
            version,
            parameters: Map::new(),
            from: from.to_string(),
            initial_cash: "100000".into(),
            commission_rate: COMMISSION,
            slippage_bps: SLIPPAGE_BPS,
            provider: Default::default(),
            settings: SETTINGS,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap()
        .trading_id
}

fn operation_costed(root: &std::path::Path, d: &Definition, from: Date) -> String {
    let (strategy_id, version) = saved(root, d);
    OperationStore::new(root)
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            name: None,
            strategy_id: strategy_id.clone(),
            version,
            parameters: Map::new(),
            from: from.to_string(),
            account: OperationAccount {
                kind: AccountKind::Virtual,
                account_id: None,
                initial_cash: "100000".into(),
            },
            commission_rate: COMMISSION,
            slippage_bps: SLIPPAGE_BPS,
            provider: Default::default(),
            settings: SETTINGS,
            budget_jpy: "100000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap()
        .operation_id
}

/// What is wrong with the values of one Strategy (`None`: nothing). A Preview with the costs
/// and sizing of an operation, the same in a sweep, as a Paper Trading and as an operation
/// (advanced at once and day by day) must write the same fills and the same cash and equity,
/// bit for bit; and today's judgement must say what the long run said on its last day.
fn judge_values(case: &Case) -> Option<String> {
    let w = case.world.build();
    let sessions = w.sessions[..SESSIONS].to_vec();
    let (_root, view) = w.open();
    let (first, last) = (sessions[FIRST], sessions[SESSIONS - 1]);
    let d = case.definition();
    if !qrp_strategy::Strategy::check(&d, &[])
        .diagnostics
        .is_empty()
    {
        return None;
    }
    let request = operation_request(first, last);
    let single = catch_unwind(AssertUnwindSafe(|| {
        let area = tempfile::tempdir().unwrap();
        qrp_strategy::preview(&view, &d, &[], &request, area.path(), |_| {
            ControlFlow::Continue(())
        })
        .map(|_| facts_of(&PreviewArea::open(area.path()).unwrap()))
        .map_err(|e| e.code.to_owned())
    }));
    let single = match single {
        Ok(Ok(facts)) => facts,
        Ok(Err(_)) => return None, // a refusal: the first form compares those
        Err(_) => return Some("the costed Preview panics".to_owned()),
    };
    VALUE_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if single.iter().any(|l| l.starts_with("fill")) {
        VALUE_FILLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    if single
        .iter()
        .any(|l| l.starts_with("fill") && l.split(' ').nth(3).is_some_and(|q| q.starts_with('-')))
    {
        VALUE_SOLD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    // A Paper Trading and an operation advanced to the last day at once.
    let now = format!("{last}T10:00:00Z");
    let (_r, full) = truncated(&case.world, SESSIONS - 1);
    let root = tempfile::tempdir().unwrap();
    let trading = paper_costed(root.path(), &d, first);
    let operation = operation_costed(root.path(), &d, first);
    let advanced = catch_unwind(AssertUnwindSafe(|| {
        advance(&full, root.path(), &trading, "build", &now).map_err(|e| e.code.to_owned())?;
        advance_operation(&full, root.path(), &operation, "build", &now)
            .map_err(|e| e.code.to_owned())?;
        Ok::<_, String>((
            facts_of(&PreviewArea::open(&TradingStore::new(root.path()).area(&trading)).unwrap()),
            facts_of(
                &PreviewArea::open(&OperationStore::new(root.path()).area(&operation)).unwrap(),
            ),
        ))
    }));
    let (paper, operated) = match advanced {
        Ok(Ok(both)) => both,
        Ok(Err(code)) => {
            return Some(format!(
                "values: Paper/operation refuse ({code}) where the Preview ran"
            ));
        }
        Err(_) => {
            return Some("values: Paper or operation panics where the Preview ran".to_owned());
        }
    };
    let differ = |name: &str, other: &[String]| -> Option<String> {
        let at = single.iter().zip(other).position(|(a, b)| a != b);
        (single != other).then(|| {
            format!(
                "values: {name} differs from the Preview at line {:?} ({} / {} lines): {:?} / {:?}",
                at,
                single.len(),
                other.len(),
                at.map(|k| &single[k]),
                at.map(|k| &other[k])
            )
        })
    };
    if let Some(why) = differ("the operation", &operated) {
        return Some(why);
    }
    if let Some(why) = differ("the Paper Trading", &paper) {
        return Some(why);
    }
    // The sweep, with the same request.
    let area = tempfile::tempdir().unwrap();
    let parameters: [(&str, qrp_dsl::ParamValue); 0] = [];
    let sets = [PreviewSet {
        definition: &d,
        parameters: &parameters,
        area: area.path(),
    }];
    let swept = catch_unwind(AssertUnwindSafe(|| {
        preview_sets(&view, &sets, &request, &mut Quiet)
    }));
    match swept {
        Ok(results) if results[0].is_ok() => {
            if let Some(why) = differ(
                "a sweep",
                &facts_of(&PreviewArea::open(area.path()).unwrap()),
            ) {
                return Some(why);
            }
        }
        Ok(_) => return Some("values: the sweep refuses where the Preview ran".to_owned()),
        Err(_) => return Some("values: the sweep panics".to_owned()),
    }
    // Day by day, through the days the first form steps.
    let by_day = tempfile::tempdir().unwrap();
    let operation = operation_costed(by_day.path(), &d, first);
    for upto in [FIRST + 2, FIRST + 5, SESSIONS - 1] {
        let (_r3, view3) = truncated(&case.world, upto);
        let day = sessions[upto];
        let stepped = catch_unwind(AssertUnwindSafe(|| {
            advance_operation(
                &view3,
                by_day.path(),
                &operation,
                "build",
                &format!("{day}T10:00:00Z"),
            )
            .map_err(|e| e.code.to_owned())
        }));
        if !matches!(stepped, Ok(Ok(_))) {
            return Some("values: an operation day by day stops where the Preview ran".to_owned());
        }
    }
    let daily =
        facts_of(&PreviewArea::open(&OperationStore::new(by_day.path()).area(&operation)).unwrap());
    if let Some(why) = differ("an operation day by day", &daily) {
        return Some(why);
    }
    // Today's judgement against the last day of the long run: what the roles say of each
    // instrument's candidacy and values (the long run decides with its holdings, so the Exit
    // of a held instrument is not compared).
    let settings = qrp_dsl::Settings {
        target_gross_budget_jpy: SETTINGS.target_gross_budget_jpy,
        minimum_purchasable_lots: SETTINGS.minimum_purchasable_lots,
    };
    let judged_area = tempfile::tempdir().unwrap();
    let judged = catch_unwind(AssertUnwindSafe(|| {
        qrp_strategy::judge(&view, &d, &[], settings, None, judged_area.path())
    }));
    let Ok(Ok(judged)) = judged else {
        return Some("judge: today's judgement refuses or panics where the Preview ran".to_owned());
    };
    if judged.day != last {
        return Some(format!(
            "judge: the judged day {} is not the last day {last}",
            judged.day
        ));
    }
    let long = tempfile::tempdir().unwrap();
    qrp_strategy::preview(
        &view,
        &d,
        &[],
        &operation_request(first, last),
        long.path(),
        |_| ControlFlow::Continue(()),
    )
    .unwrap();
    let key = |rows: Vec<qrp_strategy::DecisionRow>| -> Vec<String> {
        rows.into_iter()
            .map(|r| {
                let bits = |v: &qrp_strategy::RoleValue| (v.value.map(f64::to_bits), v.reason);
                format!(
                    "{} {} {} {:?} {:?}",
                    r.instrument_id,
                    r.qualification,
                    r.order_qualification,
                    r.filter.as_ref().map(bits),
                    bits(&r.entry)
                )
            })
            .collect()
    };
    let today = key(PreviewArea::open(judged_area.path())
        .unwrap()
        .last_day_decisions()
        .unwrap());
    let then = key(PreviewArea::open(long.path())
        .unwrap()
        .last_day_decisions()
        .unwrap());
    (today != then).then(|| {
        format!(
            "judge: today's judgement differs from the long run's last day: {today:?} / {then:?}"
        )
    })
}

/// The generated strategies must really have run, filled and sold, or a test that checks
/// nothing passes: a lower bound on each count (a quarter to a third of the strategies, far
/// under what the default seeds reach), enforced from 20 strategies up (a short run by hand
/// with `*_N` set small is not held to it).
fn enough(label: &str, count: usize, counts: &[(&str, usize, usize)]) {
    if count < 20 {
        return;
    }
    for &(name, got, divisor) in counts {
        assert!(
            got * divisor >= count,
            "{label}: only {got} of {count} strategies {name}: the test checks too little"
        );
    }
}

#[test]
fn every_generated_strategy_has_the_same_values_in_every_way_and_the_same_judgement() {
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("EXPR_SEED", 1), env("EXPR_N", 60) as usize);
    std::panic::set_hook(Box::new(|_| {}));
    let mut r = Rng::new(seed);
    let (mut judged, mut failures) = (0, Vec::new());
    let mut index = 0;
    while index < count {
        let world_seed = r.next() % 1_000_000;
        let world = make_world(&mut r, world_seed);
        let group: Vec<Case> = (0..4.min(count - index))
            .map(|_| make_case(&mut r, &world))
            .collect();
        for case in &group {
            judged += 1;
            if let Some(why) = judge_values(case) {
                failures.push(format!("{why}\n  case: {}", case.describe()));
            }
        }
        index += group.len();
    }
    let _ = std::panic::take_hook();
    println!(
        "VALUES|seed={seed} strategies={count} judged={judged} ran={} with_fills={} with_sales={} failures={}",
        VALUE_RUNS.load(std::sync::atomic::Ordering::Relaxed),
        VALUE_FILLED.load(std::sync::atomic::Ordering::Relaxed),
        VALUE_SOLD.load(std::sync::atomic::Ordering::Relaxed),
        failures.len()
    );
    let load = |a: &std::sync::atomic::AtomicUsize| a.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(judged, count, "every strategy is judged");
    enough(
        "values",
        count,
        &[
            ("ran", load(&VALUE_RUNS), 3),
            ("filled", load(&VALUE_FILLED), 5),
            ("sold", load(&VALUE_SOLD), 6),
        ],
    );
    assert!(
        failures.is_empty(),
        "EXPR_SEED={seed} EXPR_N={count}: {} failed\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// Long worlds with the shapes of the data that broke before: stored states (recursive functions
// with `start=`), splits and consolidations, halted days, one-price days at the limit, a
// delisting that settles a holding, a supervised stretch; judged on several days along the way.
// ---------------------------------------------------------------------------------------------

/// Entries that carry a state from one day to the next (the derived store keeps those with
/// `start=`) beside a history function.
const LONG_ENTRIES: [&str; 5] = [
    "linear_score(ema(s.close, 5, start=first) - s.close, -2, 2)",
    "digital_score(wilder_mean(s.close, 6, start=first) - s.close, 0, 3)",
    "linear_score(rolling_mean(s.close, 3) - s.close, -2, 2)",
    "linear_score(ema(s.volume, 4, start=first) / s.volume, 0.5, 2)",
    "linear_score(ema(s.close, 3, start=first) - wilder_mean(s.close, 8, start=first), -1, 1)",
];

const LONG_SESSIONS: usize = 110;

#[derive(Clone, Debug)]
struct LongSpec {
    seed: u64,
    instruments: usize,
    /// (instrument, session, factor): the raw prices from then on are `factor` times what they
    /// were, and the day's AdjFactor says so.
    change: Option<(usize, usize, f64)>,
    /// A second change of the same instrument within a few days (a factor-only day between).
    again: Option<(usize, f64)>,
    halt: Option<usize>,
    gap: Option<(usize, usize)>,
    /// (instrument, session): a one-price day at the upper limit.
    jump: Option<(usize, usize)>,
    /// (instrument, last session with a row): delisted the day after.
    delist: Option<(usize, usize)>,
    /// (instrument, designated, released).
    supervised: Option<(usize, usize, usize)>,
}

struct Bar {
    code: &'static str,
    k: usize,
    o: f64,
    h: f64,
    l: f64,
    c: f64,
    v: f64,
    f: f64,
}

impl LongSpec {
    fn bars(&self) -> Vec<Bar> {
        let mut r = Rng::new(self.seed);
        let mut out = Vec::new();
        for (n, code) in CODES.iter().enumerate().take(self.instruments) {
            let mut close = 10.0 + n as f64;
            let mut scale = 1.0;
            let mut stop = false;
            for k in 0..LONG_SESSIONS {
                let volume = [500.0, 1000.0, 2000.0, 3000.0, 4000.0][r.below(5)];
                let step = (r.below(5) as f64 - 2.0) * 0.7;
                let missing = self.halt == Some(k)
                    || self.gap == Some((n, k))
                    || self
                        .gap
                        .is_some_and(|(g, at)| g == n && k == at + 1 && n == 1);
                let mut factor = 1.0;
                let mut ratio = 1.0;
                if let Some((c, at, f)) = self.change
                    && c == n
                    && at == k
                {
                    factor = f;
                    ratio = f;
                }
                if let (Some((c, at, _)), Some((gap, f))) = (self.change, self.again)
                    && c == n
                    && at + gap == k
                {
                    factor = f;
                    ratio = f;
                }
                scale *= ratio;
                let open = close * ratio;
                if self.delist.is_some_and(|(d, last)| d == n && k > last) {
                    stop = true;
                }
                let jump = self.jump == Some((n, k));
                let (o, h, l, c) = if jump {
                    // The upper limit of a price under 100 yen is 30 yen above the last close.
                    let top = close * ratio + 30.0;
                    (top, top, top, top)
                } else {
                    let c = (open + step * scale).clamp(8.0 * scale, 16.0 * scale);
                    (open, open.max(c), open.min(c), c)
                };
                close = c;
                if !missing && !stop {
                    out.push(Bar {
                        code,
                        k,
                        o,
                        h,
                        l,
                        c,
                        v: volume,
                        f: factor,
                    });
                }
            }
        }
        out
    }

    /// The world with the rows up to session `upto` (its sessions cut to that day).
    fn world_upto(&self, upto: usize) -> World {
        let mut w = World::new("2024-01-02", "2024-06-28");
        for b in self.bars().iter().filter(|b| b.k <= upto) {
            if b.o == b.h && b.h == b.l && b.l == b.c {
                w.ohlcv(b.code, b.k, (b.o, b.h, b.l, b.c), b.v);
            } else {
                w.row(b.code, b.k, b.o, b.c, Some(b.v), Some(b.f));
            }
        }
        for code in CODES.iter().take(self.instruments) {
            w.classify(code);
        }
        let sessions = w.sessions.clone();
        let at = |k: usize| sessions[k.min(sessions.len() - 1)];
        if let Some((n, last)) = self.delist {
            let code = &CODES[n][..4];
            let day = at(last + 1);
            w.delisting_listed(code, day);
        }
        if let Some((n, a, b)) = self.supervised {
            let (a, b) = (at(a), at(b));
            w.supervised(&CODES[n][..4], a, Some(b));
        }
        w.sessions.truncate(upto + 1);
        w
    }
}

#[derive(Clone, Debug)]
struct LongCase {
    spec: LongSpec,
    entry: usize,
    exit: Cond,
    held: Option<Cond>,
    exit1: Option<Cond>,
}

impl LongCase {
    fn definition(&self) -> Definition {
        let mut d = definition(LONG_ENTRIES[self.entry], &self.exit.render(), 0.5);
        if let Some(held) = &self.held {
            let own = d.exit_held.take();
            d.exit_held = Some(match own {
                Some(own) => format!("{own} | {}", held.render()),
                None => held.render(),
            });
        }
        d.exit1 = self.exit1.as_ref().map(Cond::render);
        d
    }
}

fn make_long(r: &mut Rng) -> LongCase {
    let instruments = 2 + r.below(2);
    let seed = r.next() % 1_000_000;
    let pick = |r: &mut Rng, n: usize| r.below(n);
    let change = r.chance(2).then(|| {
        (
            pick(r, instruments),
            25 + r.below(60),
            [0.5, 0.2, 2.0, 3.0, 1.5][r.below(5)],
        )
    });
    let again =
        (change.is_some() && r.chance(3)).then(|| (1 + r.below(3), [0.5, 2.0, 1.5][r.below(3)]));
    let market = Reads {
        position: false,
        snapshot: false,
        track: false,
    };
    let held = Reads {
        position: true,
        snapshot: false,
        track: false,
    };
    LongCase {
        spec: LongSpec {
            seed,
            instruments,
            change,
            again,
            halt: r.chance(3).then(|| 20 + r.below(80)),
            gap: r
                .chance(3)
                .then(|| (pick(r, instruments), 10 + r.below(90))),
            jump: r
                .chance(3)
                .then(|| (pick(r, instruments), 15 + r.below(80))),
            delist: r
                .chance(3)
                .then(|| (pick(r, instruments), 40 + r.below(60))),
            supervised: r.chance(4).then(|| {
                let a = 20 + r.below(60);
                (pick(r, instruments), a, a + 3 + r.below(15))
            }),
        },
        entry: r.below(LONG_ENTRIES.len()),
        exit: {
            let reads = if r.chance(4) { held } else { market };
            cond(r, 3, reads)
        },
        held: (!r.chance(4)).then(|| cond(r, 3, held)),
        exit1: r.chance(3).then(|| cond(r, 3, held)),
    }
}

static LONG_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LONG_SOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LONG_RESUMED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LONG_JUDGED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn decision_keys(rows: Vec<qrp_strategy::DecisionRow>) -> Vec<String> {
    rows.into_iter()
        .map(|r| {
            let bits = |v: &qrp_strategy::RoleValue| (v.value.map(f64::to_bits), v.reason);
            format!(
                "{} {} {} {:?} {:?}",
                r.instrument_id,
                r.qualification,
                r.order_qualification,
                r.filter.as_ref().map(bits),
                bits(&r.entry)
            )
        })
        .collect()
}

/// What is wrong with a long world's Strategy (`None`: nothing).
fn long_check(case: &LongCase) -> Option<String> {
    let spec = &case.spec;
    let d = case.definition();
    if !qrp_strategy::Strategy::check(&d, &[])
        .diagnostics
        .is_empty()
    {
        return None;
    }
    let all = spec.world_upto(LONG_SESSIONS - 1);
    let sessions = all.sessions.clone();
    let (_root, view) = all.open();
    let (first, last) = (sessions[8], sessions[LONG_SESSIONS - 1]);
    let request = operation_request(first, last);
    let run = |view: &qrp_data::View, request: &qrp_strategy::PreviewRequest| {
        catch_unwind(AssertUnwindSafe(|| {
            let area = tempfile::tempdir().unwrap();
            qrp_strategy::preview(view, &d, &[], request, area.path(), |_| {
                ControlFlow::Continue(())
            })
            .map(|_| area)
            .map_err(|e| e.code.to_owned())
        }))
    };
    let area = match run(&view, &request) {
        Ok(Ok(area)) => area,
        Ok(Err(_)) => return None,
        Err(_) => return Some("the long Preview panics".to_owned()),
    };
    let single = facts_of(&PreviewArea::open(area.path()).unwrap());
    // `LONG_DUMP=<file>`: the facts of every run are appended, to compare two builds.
    if let Ok(path) = std::env::var("LONG_DUMP") {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "case {:?} {}", case.spec, case.definition().entry).unwrap();
        for line in &single {
            writeln!(file, "{line}").unwrap();
        }
    }
    LONG_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if single
        .iter()
        .any(|l| l.starts_with("fill") && l.split(' ').nth(3).is_some_and(|q| q.starts_with('-')))
    {
        LONG_SOLD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    // Paper and operation to the last day, then the operation in steps.
    let now = format!("{last}T10:00:00Z");
    let root = tempfile::tempdir().unwrap();
    let trading = paper_costed(root.path(), &d, first);
    let operation = operation_costed(root.path(), &d, first);
    let advanced = catch_unwind(AssertUnwindSafe(|| {
        advance(&view, root.path(), &trading, "build", &now).map_err(|e| e.code.to_owned())?;
        advance_operation(&view, root.path(), &operation, "build", &now)
            .map_err(|e| e.code.to_owned())?;
        Ok::<_, String>((
            facts_of(&PreviewArea::open(&TradingStore::new(root.path()).area(&trading)).unwrap()),
            facts_of(
                &PreviewArea::open(&OperationStore::new(root.path()).area(&operation)).unwrap(),
            ),
        ))
    }));
    match advanced {
        Ok(Ok((paper, operated))) => {
            if paper != single {
                let at = single.iter().zip(&paper).position(|(a, b)| a != b);
                return Some(format!(
                    "long values: the Paper Trading differs from the Preview at {at:?}: {:?} / {:?}",
                    at.map(|k| &single[k]),
                    at.map(|k| &paper[k])
                ));
            }
            if operated != single {
                let at = single.iter().zip(&operated).position(|(a, b)| a != b);
                return Some(format!(
                    "long values: the operation differs from the Preview at {at:?}: {:?} / {:?}",
                    at.map(|k| &single[k]),
                    at.map(|k| &operated[k])
                ));
            }
        }
        Ok(Err(code)) => {
            return Some(format!(
                "long values: Paper/operation refuse ({code}) where the Preview ran"
            ));
        }
        Err(_) => return Some("long values: Paper or operation panics".to_owned()),
    }
    let by_day = tempfile::tempdir().unwrap();
    let operation = operation_costed(by_day.path(), &d, first);
    for upto in [20, 37, 55, 76, 94, LONG_SESSIONS - 1] {
        let (_r, view_k) = spec.world_upto(upto).open();
        let day = sessions[upto];
        let stepped = catch_unwind(AssertUnwindSafe(|| {
            advance_operation(
                &view_k,
                by_day.path(),
                &operation,
                "build",
                &format!("{day}T10:00:00Z"),
            )
            .map_err(|e| e.code.to_owned())
        }));
        if !matches!(stepped, Ok(Ok(_))) {
            return Some(format!(
                "long values: an operation stepped to day {upto} stops where the Preview ran"
            ));
        }
    }
    let daily =
        facts_of(&PreviewArea::open(&OperationStore::new(by_day.path()).area(&operation)).unwrap());
    if daily != single {
        let at = single.iter().zip(&daily).position(|(a, b)| a != b);
        return Some(format!(
            "long values: an operation day by day differs from the Preview at {at:?}: {:?} / {:?}",
            at.map(|k| &single[k]),
            at.map(|k| &daily[k])
        ));
    }
    // Today's judgement on days along the way: cold from the view up to that day, against the
    // long run's last day (the run to that day), and from the stored states of the derived store
    // extended by the days since the last update.
    let settings = qrp_dsl::Settings {
        target_gross_budget_jpy: SETTINGS.target_gross_budget_jpy,
        minimum_purchasable_lots: SETTINGS.minimum_purchasable_lots,
    };
    let compiled = qrp_strategy::Strategy::compile(&d, &[]).ok()?;
    // The series a Preview evaluates, as the daily batch gives them to the store.
    let programs: Vec<qrp_dsl::Program> = compiled
        .columns()
        .iter()
        .map(|c| c.program.clone())
        .collect();
    let items = [qrp_dsl::derived::Item {
        name: "s".to_owned(),
        programs: programs.iter().collect(),
    }];
    let options = qrp_dsl::derived::Options {
        now: 1_800_000_000,
        free_bytes: u64::MAX,
        min_free_bytes: 0,
    };
    for upto in [12, 31, 50, 73, 90, LONG_SESSIONS - 1] {
        let (_r, view_k) = spec.world_upto(upto).open();
        let day = sessions[upto];
        let Some(from_k) = sessions.get(8) else {
            continue;
        };
        let long = run(&view_k, &operation_request(*from_k, day));
        let Ok(Ok(long)) = long else { continue };
        let then = decision_keys(
            PreviewArea::open(long.path())
                .unwrap()
                .last_day_decisions()
                .unwrap(),
        );
        // Cold.
        let mut cold_view = qrp_data::DataPlane::new(_r.path()).open_view().unwrap();
        cold_view.set_derived_root(None);
        let cold_area = tempfile::tempdir().unwrap();
        let judged = catch_unwind(AssertUnwindSafe(|| {
            qrp_strategy::judge(&cold_view, &d, &[], settings, None, cold_area.path())
        }));
        let Ok(Ok(judged)) = judged else {
            return Some(format!(
                "judge: day {upto} refuses or panics where the long run ran"
            ));
        };
        LONG_JUDGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if judged.day != day {
            return Some(format!("judge: day {upto} judged {} not {day}", judged.day));
        }
        let cold = decision_keys(
            PreviewArea::open(cold_area.path())
                .unwrap()
                .last_day_decisions()
                .unwrap(),
        );
        // The long run writes a row for an instrument that has no price of its own that day
        // (its reason, `PRICE_COVERAGE_UNAVAILABLE`); the one-day run has no such row. These
        // rows, and only these, are left out of the long run's side; the one-day side must have
        // none; every other row is the same.
        let unpriced = |row: &String| row.split(' ').nth(1) == Some("PRICE_COVERAGE_UNAVAILABLE");
        if cold.iter().any(unpriced) {
            return Some(format!(
                "judge: day {upto}, the one-day judgement has a PRICE_COVERAGE_UNAVAILABLE row: {cold:?}"
            ));
        }
        let then_priced: Vec<String> = then.iter().filter(|r| !unpriced(r)).cloned().collect();
        if cold != then_priced {
            return Some(format!(
                "judge: day {upto}, today's judgement differs from the long run's last day: {cold:?} / {then:?}"
            ));
        }
        // Resumed: the store built up to three days earlier and extended by the new days.
        let early = upto.saturating_sub(3).max(10);
        let (_r2, view_early) = spec.world_upto(early).open();
        let built = qrp_dsl::derived::update(&view_early, &items, &options);
        if built.is_err() {
            continue;
        }
        let rows: Vec<serde_json::Value> = spec
            .bars()
            .iter()
            .filter(|b| b.k > early && b.k <= upto)
            .map(|b| {
                serde_json::json!({
                    "Date": sessions[b.k].to_string(), "Code": b.code,
                    "O": b.o, "H": b.h, "L": b.l, "C": b.c, "Vo": b.v, "AdjFactor": b.f,
                })
            })
            .collect();
        let plane = qrp_data::DataPlane::new(_r2.path());
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_daily_bars(serde_json::json!({ "data": rows }).to_string().as_bytes())
            .unwrap();
        ingest.publish().unwrap();
        let view_resumed = plane.open_view().unwrap();
        if qrp_dsl::derived::update(&view_resumed, &items, &options).is_err() {
            continue;
        }
        let resumed_area = tempfile::tempdir().unwrap();
        let judged = catch_unwind(AssertUnwindSafe(|| {
            qrp_strategy::judge(&view_resumed, &d, &[], settings, None, resumed_area.path())
        }));
        let Ok(Ok(_)) = judged else {
            return Some(format!(
                "judge: day {upto} from the stored states refuses or panics"
            ));
        };
        let resumed = decision_keys(
            PreviewArea::open(resumed_area.path())
                .unwrap()
                .last_day_decisions()
                .unwrap(),
        );
        LONG_RESUMED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if resumed != then_priced {
            return Some(format!(
                "judge: day {upto} from the stored states (built at {early}) differs from the long run: {resumed:?} / {then:?}"
            ));
        }
    }
    None
}

#[test]
fn long_worlds_with_stored_states_and_events_agree_in_values_and_judgement() {
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("LONG_SEED", 1), env("LONG_N", 12) as usize);
    set_price_scale(1.0);
    if std::env::var("LONG_QUIET").is_ok() {
        std::panic::set_hook(Box::new(|_| {}));
    }
    let mut r = Rng::new(seed);
    let mut failures = Vec::new();
    for _ in 0..count {
        let case = make_long(&mut r);
        if let Some(why) = long_check(&case) {
            failures.push(format!(
                "{why}\n  case: {case:?}\n  definition: {:?}",
                case.definition()
            ));
        }
    }
    if std::env::var("LONG_QUIET").is_ok() {
        let _ = std::panic::take_hook();
    }
    println!(
        "LONG|seed={seed} strategies={count} ran={} with_sales={} judged_days={} resumed_days={} failures={}",
        LONG_RUNS.load(std::sync::atomic::Ordering::Relaxed),
        LONG_SOLD.load(std::sync::atomic::Ordering::Relaxed),
        LONG_JUDGED.load(std::sync::atomic::Ordering::Relaxed),
        LONG_RESUMED.load(std::sync::atomic::Ordering::Relaxed),
        failures.len()
    );
    let load = |a: &std::sync::atomic::AtomicUsize| a.load(std::sync::atomic::Ordering::Relaxed);
    enough(
        "long",
        count,
        &[
            ("ran", load(&LONG_RUNS), 3),
            ("sold", load(&LONG_SOLD), 6),
            ("were judged on a day", load(&LONG_JUDGED), 1),
            ("were resumed on a day", load(&LONG_RESUMED), 1),
        ],
    );
    assert!(
        failures.is_empty(),
        "LONG_SEED={seed} LONG_N={count}: {} failed\n{}",
        failures.len(),
        failures.join("\n")
    );
}
