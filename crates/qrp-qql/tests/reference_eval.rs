//! A second, plain evaluation of the expressions a generator makes, against the DSL's.
//!
//! The generator's grammar (prices, conditions, `lag`, `rolling_mean`, `clip`, `if`,
//! `is_known`, the three-valued `&` `|` `!`) is evaluated here over the rows of a small world
//! as a tree is read: no optimization, no vectors, a value that is not known is `None` and a
//! condition that is not known is `None`. The QQL search then counts the rows an expression is
//! true on and sums the values it gives; the two must agree. Where they do not, the
//! expression is shrunk to the smallest one that still differs.
//!
//! What it is for: the paths of the DSL that evaluate the same text differently (constant
//! columns, the first sessions of a history, a row that is missing) and give a wrong value
//! without failing. A Preview's trades do not show those; a value does.
//!
//! `REF_SEED` (default 1) and `REF_N` (default 200) set what is made.

#[path = "../../qrp-strategy/tests/common/exprgen.rs"]
mod exprgen;

use exprgen::*;
use qrp_data::{DataPlane, Date, View};
use serde_json::{Value, json};
use tempfile::TempDir;

const CODES: [&str; 5] = ["13010", "13020", "13030", "13040", "13050"];
const SESSIONS: usize = 70;

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// One row of an instrument on a session.
#[derive(Clone, Copy, Debug)]
struct Row {
    close: f64,
    volume: f64,
}

struct World {
    _root: TempDir,
    view: View,
    sessions: Vec<Date>,
    /// `rows[k][t]`: instrument `k` on session `t`, `None` where it has no row.
    rows: Vec<Vec<Option<Row>>>,
}

/// `halt`: a session nobody has a row of; `gap`: an instrument and the sessions it has no
/// row on while the others do.
fn world(halt: Option<usize>, gap: Option<(usize, std::ops::Range<usize>)>) -> World {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while calendar.iter().filter(|(_, s)| *s == 1u8).count() < SESSIONS {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut rows = vec![vec![None; SESSIONS]; CODES.len()];
    let (mut bars, mut master) = (Vec::new(), Vec::new());
    for (k, code) in CODES.iter().enumerate() {
        for (t, date) in sessions.iter().enumerate() {
            if halt == Some(t) {
                continue;
            }
            if let Some((g, range)) = &gap
                && *g == k
                && range.contains(&t)
            {
                continue;
            }
            let x = (t as f64 * (0.37 + k as f64 * 0.11)).sin() * 8.0 + (t * (k + 1)) as f64 * 0.05;
            // The third instrument's close never moves: every window of it is of one repeated value.
            let close = if k == 2 {
                301.7
            } else {
                (100.0 * (k + 1) as f64 + x).round()
            };
            let volume = [1000.0, 1500.0, 2000.0, 2500.0][(t * 7 + k * 3) % 4];
            rows[k][t] = Some(Row { close, volume });
            bars.push(json!({
                "Date": date.to_string(), "Code": code,
                "O": close, "H": close + 1.0, "L": close - 1.0, "C": close,
                "Vo": volume, "AdjFactor": 1.0,
            }));
            master.push(json!({
                "Date": date.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
            }));
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let calendar_rows: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": calendar_rows }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    World {
        _root: root,
        view,
        sessions,
        rows,
    }
}

// ----- the plain evaluation -----

/// A series of an instrument over the sessions.
type Series = Vec<Option<f64>>;

fn compare(a: f64, op: usize, b: f64) -> bool {
    match op {
        0 => a > b,
        1 => a < b,
        2 => a >= b,
        3 => a <= b,
        _ => a == b,
    }
}

/// The sample moments about the window's own means (as docs/spec/dsl.md says of
/// `rolling_corr` / `rolling_beta`): a series whose values are all the same has no spread and no
/// covariance, exactly; no spread to divide by is unknown.
fn pair_moments(xs: [f64; 3], ys: [f64; 3], beta: bool) -> Option<f64> {
    let moves = |v: &[f64; 3]| v.iter().any(|u| *u != v[0]);
    let (moves_x, moves_y) = (moves(&xs), moves(&ys));
    let mean = |v: &[f64; 3]| v.iter().sum::<f64>() / 3.0;
    let (mx, my) = (mean(&xs), mean(&ys));
    let (mut sxx, mut syy, mut sxy, mut left_x, mut left_y) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for k in 0..3 {
        let (dx, dy) = (xs[k] - mx, ys[k] - my);
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
        left_x += dx;
        left_y += dy;
    }
    let sxx = if moves_x {
        (sxx - left_x * left_x / 3.0).max(0.0)
    } else {
        0.0
    };
    let syy = if moves_y {
        (syy - left_y * left_y / 3.0).max(0.0)
    } else {
        0.0
    };
    let sxy = if moves_x && moves_y {
        sxy - left_x * left_y / 3.0
    } else {
        0.0
    };
    let (value, scale) = if beta {
        (sxy / syy, syy)
    } else {
        let scale = sxx.sqrt() * syy.sqrt();
        ((sxy / scale).clamp(-1.0, 1.0), scale)
    };
    (scale != 0.0).then_some(value)
}

fn price_over_rows(p: &Price, rows: &[Option<Row>]) -> Series {
    let n = rows.len();
    let zip = |a: Series, b: Series, f: &dyn Fn(f64, f64) -> f64| -> Series {
        a.iter()
            .zip(&b)
            .map(|(x, y)| Some(f((*x)?, (*y)?)))
            .collect()
    };
    match p {
        Price::Close => rows.iter().map(|r| r.map(|r| r.close)).collect(),
        Price::Add(a, b) => zip(
            price_over_rows(a, rows),
            price_over_rows(b, rows),
            &|x, y| x + y,
        ),
        Price::Sub(a, b) => zip(
            price_over_rows(a, rows),
            price_over_rows(b, rows),
            &|x, y| x - y,
        ),
        Price::Max(a, b) => zip(
            price_over_rows(a, rows),
            price_over_rows(b, rows),
            &f64::max,
        ),
        Price::Min(a, b) => zip(
            price_over_rows(a, rows),
            price_over_rows(b, rows),
            &f64::min,
        ),
        Price::Times(a, k) => {
            let k: f64 = k.parse().unwrap();
            price_over_rows(a, rows)
                .into_iter()
                .map(|x| x.map(|x| x * k))
                .collect()
        }
        Price::Abs(a) => price_over_rows(a, rows)
            .into_iter()
            .map(|x| x.map(f64::abs))
            .collect(),
        Price::Clip(a) => {
            let (lo, hi) = clip_bounds();
            price_over_rows(a, rows)
                .into_iter()
                .map(|x| x.map(|x| x.clamp(lo, hi)))
                .collect()
        }
        Price::If(c, a, b) => {
            let (c, a, b) = (
                cond_over_rows(c, rows),
                price_over_rows(a, rows),
                price_over_rows(b, rows),
            );
            (0..n)
                .map(|t| match c[t] {
                    Some(true) => a[t],
                    Some(false) => b[t],
                    None => None,
                })
                .collect()
        }
        Price::Lag(a) => {
            let a = price_over_rows(a, rows);
            (0..n)
                .map(|t| t.checked_sub(1).and_then(|u| a[u]))
                .collect()
        }
        Price::Std(a) => {
            let a = price_over_rows(a, rows);
            (0..n)
                .map(|t| {
                    let window = [t.checked_sub(2)?, t.checked_sub(1)?, t].map(|u| a[u]);
                    let [x, y, z] = window;
                    let (x, y, z) = (x?, y?, z?);
                    let mean = (x + y + z) / 3.0;
                    let squares: f64 = [x, y, z].iter().map(|v| (v - mean) * (v - mean)).sum();
                    // Three equal values have no spread: exactly zero, not a rounding's.
                    Some(if x == y && y == z {
                        0.0
                    } else {
                        (squares / 2.0).sqrt()
                    })
                })
                .collect()
        }
        Price::Zscore(a) => {
            let a = price_over_rows(a, rows);
            (0..n)
                .map(|t| {
                    let window = [t.checked_sub(2)?, t.checked_sub(1)?, t].map(|u| a[u]);
                    let [x, y, z] = window;
                    let (x, y, z) = (x?, y?, z?);
                    // Three equal values have no spread: no score (ZERO_STANDARD_DEVIATION).
                    if x == y && y == z {
                        return None;
                    }
                    let mean = [x, y, z].iter().sum::<f64>() / 3.0;
                    let squares: f64 = [x, y, z].iter().map(|v| (v - mean) * (v - mean)).sum();
                    Some((z - mean) / (squares / 2.0).sqrt())
                })
                .collect()
        }
        Price::Corr(a, b) | Price::Beta(a, b) => {
            let (a, b) = (price_over_rows(a, rows), price_over_rows(b, rows));
            let beta = matches!(p, Price::Beta(..));
            (0..n)
                .map(|t| {
                    let at = [t.checked_sub(2)?, t.checked_sub(1)?, t];
                    let xs = at.map(|u| a[u]);
                    let ys = at.map(|u| b[u]);
                    let xs = [xs[0]?, xs[1]?, xs[2]?];
                    let ys = [ys[0]?, ys[1]?, ys[2]?];
                    pair_moments(xs, ys, beta)
                })
                .collect()
        }
        Price::Mean(a) => {
            let a = price_over_rows(a, rows);
            (0..n)
                .map(|t| match (t.checked_sub(1).and_then(|u| a[u]), a[t]) {
                    (Some(x), Some(y)) => Some((x + y) / 2.0),
                    _ => None,
                })
                .collect()
        }
        Price::Field(_) | Price::Snapshot | Price::Track => panic!("a position field"),
    }
}

fn cond_over_rows(c: &Cond, rows: &[Option<Row>]) -> Vec<Option<bool>> {
    let n = rows.len();
    let volume = |t: usize| rows[t].map(|r| r.volume);
    match c {
        Cond::Prices(a, op, b) => {
            let (a, b) = (price_over_rows(a, rows), price_over_rows(b, rows));
            (0..n).map(|t| Some(compare(a[t]?, *op, b[t]?))).collect()
        }
        Cond::PriceAgainst(a, op, k) => {
            let a = price_over_rows(a, rows);
            let k = price_constant(*k);
            a.into_iter().map(|x| Some(compare(x?, *op, k))).collect()
        }
        Cond::Volume(op, k) => (0..n)
            .map(|t| Some(compare(volume(t)?, *op, volume_constant(*k))))
            .collect(),
        Cond::VolumeAgainstLag(op) => (0..n)
            .map(|t| Some(compare(volume(t)?, *op, volume(t.checked_sub(1)?)?)))
            .collect(),
        Cond::Counts(Count::Constant(a), op, Count::Constant(b)) => {
            vec![Some(compare(*a as f64, *op, *b as f64)); n]
        }
        Cond::Counts(..) => panic!("a count of the position"),
        Cond::Or(a, b) => {
            let (a, b) = (cond_over_rows(a, rows), cond_over_rows(b, rows));
            (0..n)
                .map(|t| match (a[t], b[t]) {
                    (Some(true), _) | (_, Some(true)) => Some(true),
                    (Some(false), Some(false)) => Some(false),
                    _ => None,
                })
                .collect()
        }
        Cond::And(a, b) => {
            let (a, b) = (cond_over_rows(a, rows), cond_over_rows(b, rows));
            (0..n)
                .map(|t| match (a[t], b[t]) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                })
                .collect()
        }
        Cond::Not(a) => cond_over_rows(a, rows)
            .into_iter()
            .map(|x| x.map(|x| !x))
            .collect(),
        Cond::Known(a) => price_over_rows(a, rows)
            .into_iter()
            .map(|x| Some(x.is_some()))
            .collect(),
        Cond::Rank(..) => panic!("a rank"),
    }
}

/// An instrument's history functions count its daily rows (dsl.md: a lane of an instrument
/// counts the rows it has, a session it has no row on is not counted): the expression is
/// evaluated over the rows it has, and the sessions without a row are put back as unknown.
fn on_its_rows<T: Clone>(
    rows: &[Option<Row>],
    evaluate: impl Fn(&[Option<Row>]) -> Vec<Option<T>>,
) -> Vec<Option<T>> {
    let present: Vec<usize> = (0..rows.len()).filter(|&t| rows[t].is_some()).collect();
    let compact: Vec<Option<Row>> = present.iter().map(|&t| rows[t]).collect();
    let values = evaluate(&compact);
    let mut out = vec![None; rows.len()];
    for (k, &t) in present.iter().enumerate() {
        out[t] = values[k].clone();
    }
    out
}

fn price_series(p: &Price, rows: &[Option<Row>]) -> Series {
    on_its_rows(rows, |r| price_over_rows(p, r))
}

fn cond_series(c: &Cond, rows: &[Option<Row>]) -> Vec<Option<bool>> {
    on_its_rows(rows, |r| cond_over_rows(c, r))
}

/// What the plain evaluation gives over the decision days `from..=to` (the rows that exist):
/// how many rows the condition is true on, or how many the price is known on and their sum.
fn reference_count(world: &World, c: &Cond, from: usize, to: usize) -> u64 {
    let mut n = 0;
    for rows in &world.rows {
        let series = cond_series(c, rows);
        n += (from..=to)
            .filter(|&t| rows[t].is_some() && series[t] == Some(true))
            .count() as u64;
    }
    n
}

fn reference_sum(world: &World, p: &Price, from: usize, to: usize) -> (u64, f64) {
    let (mut n, mut sum) = (0, 0.0);
    for rows in &world.rows {
        let series = price_series(p, rows);
        for t in from..=to {
            if rows[t].is_some()
                && let Some(x) = series[t]
            {
                n += 1;
                sum += x;
            }
        }
    }
    (n, sum)
}

// ----- the DSL's -----

/// The refusals of the DSL, by code: an expression it does not run is not compared.
static REFUSED: std::sync::Mutex<std::collections::BTreeMap<String, usize>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn search(
    world: &mut World,
    from: usize,
    to: usize,
    filter: &str,
    measure: &str,
) -> Option<(u64, f64)> {
    let query = json!({
        "kind": "search",
        "period": {"from": world.sessions[from].to_string(), "to": world.sessions[to].to_string()},
        "where": filter,
        "let": {"x": measure},
        "agg": {"n": "count()", "k": "known(x)", "s": "sum(x)"},
    });
    let refused = |e: qrp_qql::QqlError| {
        *REFUSED
            .lock()
            .unwrap()
            .entry(format!(
                "{} {}",
                e.code,
                e.message.chars().take(60).collect::<String>()
            ))
            .or_insert(0) += 1;
    };
    let search = match qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures) {
        Ok(search) => search,
        Err(e) => {
            refused(e);
            return None;
        }
    };
    let out = match qrp_qql::run_with(
        &mut world.view,
        None,
        &search,
        qrp_qql::Passes::One,
        qrp_qql::Share::Never,
    ) {
        Ok(out) => out,
        Err(e) => {
            refused(e);
            return None;
        }
    };
    let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    let row = out.rows.first()?;
    Some((
        row[col("n")].as_u64().unwrap_or(0),
        row[col("s")].as_f64().unwrap_or(0.0),
    ))
}

/// Why the DSL's value and the plain one differ for a condition, if they do.
fn differs_cond(world: &mut World, c: &Cond, from: usize, to: usize) -> Option<String> {
    let want = reference_count(world, c, from, to);
    let text = c.render();
    let got = search(world, from, to, &text, "s.close")?.0;
    (got != want).then(|| format!("rows true: DSL {got}, plain {want}"))
}

fn differs_price(world: &mut World, p: &Price, from: usize, to: usize) -> Option<String> {
    let (want_n, want_sum) = reference_sum(world, p, from, to);
    let text = p.render();
    let (got_n, got_sum) = search(world, from, to, &format!("is_known({text})"), &text)?;
    if got_n != want_n {
        return Some(format!("rows known: DSL {got_n}, plain {want_n}"));
    }
    ((got_sum - want_sum).abs() > 1e-9 * want_sum.abs().max(1.0))
        .then(|| format!("sum: DSL {got_sum}, plain {want_sum}"))
}

#[test]
fn generated_expressions_have_the_value_of_the_plain_evaluation() {
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("REF_SEED", 1), env("REF_N", 200) as usize);
    set_price_scale(35.0);
    let mut worlds = [
        ("plain", world(None, None)),
        ("halt", world(Some(30), None)),
        ("gap", world(None, Some((1, 20..24)))),
        // An instrument listed at session 25: its first rows have no history.
        ("late", world(None, Some((3, 0..25)))),
    ];
    let mut r = Rng::new(seed);
    let none = Reads {
        position: false,
        snapshot: false,
        track: false,
    };
    let mut failures: Vec<String> = Vec::new();
    let (mut compared, mut skipped) = (0, 0);
    // The window of one repeated value has no spread (旧番号 1179): `rolling_std(x, 3) == 0` on the
    // instrument whose close never moves, over what is built on that close.
    let inners = [
        Price::Close,
        Price::Mean(Box::new(Price::Close)),
        Price::Lag(Box::new(Price::Close)),
        Price::Times(Box::new(Price::Close), "1.1"),
        Price::Sub(Box::new(Price::Close), Box::new(Price::Close)),
    ];
    for (world_name, world) in worlds.iter_mut() {
        for inner in &inners {
            for op in [0, 1, 2, 3, 4] {
                let c = Cond::Prices(
                    Box::new(Price::Std(Box::new(inner.clone()))),
                    op,
                    Box::new(Price::Times(Box::new(Price::Close), "0")),
                );
                compared += 1;
                if let Some(why) = differs_cond(world, &c, 3, SESSIONS - 3) {
                    failures.push(format!("{world_name}: {why}\n  {}", c.render()));
                }
            }
        }
    }
    for n in 0..count {
        let which = r.below(worlds.len());
        let (name, world) = &mut worlds[which];
        // From a session with history before it, to one before the end.
        let (from, to) = (3 + r.below(10), SESSIONS - 2 - r.below(10));
        if r.chance(2) {
            let c = cond(&mut r, 3, none);
            if c.render().contains("rank(") {
                skipped += 1;
                continue;
            }
            compared += 1;
            if let Some(why) = differs_cond(world, &c, from, to) {
                // Shrink: the smallest condition that still differs.
                let mut small = c.clone();
                'shrink: loop {
                    for s in small.smaller() {
                        if differs_cond(world, &s, from, to).is_some() {
                            small = s;
                            continue 'shrink;
                        }
                    }
                    break;
                }
                failures.push(format!(
                    "#{n} {name} sessions {from}..={to}: {why}\n  {}\n  smallest: {}",
                    c.render(),
                    small.render()
                ));
            }
        } else {
            let p = price(&mut r, 3, none);
            if p.render().contains("rank(") {
                skipped += 1;
                continue;
            }
            compared += 1;
            if let Some(why) = differs_price(world, &p, from, to) {
                let mut small = p.clone();
                'shrink: loop {
                    for s in small.smaller() {
                        if differs_price(world, &s, from, to).is_some() {
                            small = s;
                            continue 'shrink;
                        }
                    }
                    break;
                }
                failures.push(format!(
                    "#{n} {name} sessions {from}..={to}: {why}\n  {}\n  smallest: {}",
                    p.render(),
                    small.render()
                ));
            }
        }
    }
    println!(
        "REF|seed={seed} n={count} compared={compared} skipped={skipped} refused={:?} failures={}",
        REFUSED.lock().unwrap(),
        failures.len()
    );
    for f in failures.iter().take(8) {
        println!("{f}");
    }
    assert!(failures.is_empty(), "REF_SEED={seed} REF_N={count}");
}
