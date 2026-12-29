//! The synthetic world of three markets (`qrp_data::synthetic_world`, 旧Issue 2215) through
//! `instruments`: choosing a market, running one fixed Strategy, the per-instrument answer.
//! The test that runs always is small; `measure` (ignored) prints what is looked at on a
//! world of the size given by `WORLD` (`n1,n2,n3`, default 40,40,40). Nothing here is tuned to
//! what it shows: the Strategy, the period, the seed and the sizes are written before a run.

use qrp_data::synthetic_world::{FROM, MARKETS, TO, responses, write};
use qrp_data::{DataPlane, Date, View};
use qrp_qql::QqlError;
use qrp_qql::instruments::{compile, run_with};
use qrp_qql::portfolio::Resolved;
use qrp_strategy::script::{lift, lower};
use qrp_strategy::{Definition, Threshold};
use serde_json::{Value, json};
use std::time::Instant;
use tempfile::TempDir;

/// The one Strategy of the demonstration: it buys an instrument whose close is more than
/// 3% under its 5-session mean (a scale-free rule, so it means the same at 150 yen and at
/// 9,000), sells at -3% from its entry or after 6 sessions.
fn definition(markets: &str) -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$w:5\nimport primary jquants.equity.daily as s{markets}"),
        filter: None,
        entry: "linear_score(rolling_mean(s.close, $w) / s.close - 1, -0.05, 0.05)".into(),
        exit: "s.close < position.entry_price * 0.97 | position.bars_held >= 6".into(),
        exit1: None,
        entry_threshold: Threshold::Value(0.6),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn resolve(strategy: &Value) -> Result<Resolved, QqlError> {
    let markets = match strategy["id"].as_str() {
        Some("all") => "",
        Some("p") => " markets 111",
        Some("s") => " markets 112",
        Some("g") => " markets 113",
        _ => {
            let written = &strategy["definition"];
            let lowered = lower(written["script"].as_str().expect("a script")).unwrap();
            return Ok(Resolved {
                source: written.clone(),
                definition: lowered.definition(),
            });
        }
    };
    let script = lift(&definition(markets));
    Ok(Resolved {
        source: json!({"script": script}),
        definition: lower(&script).unwrap().definition(),
    })
}

fn world(counts: [usize; 3]) -> (TempDir, View, f64) {
    let dir = tempfile::tempdir().unwrap();
    let started = Instant::now();
    write(dir.path(), counts).unwrap();
    let made = started.elapsed().as_secs_f64();
    let view = DataPlane::new(dir.path()).open_view().unwrap();
    (dir, view, made)
}

fn ask(view: &mut View, strategy: &str) -> (Value, f64) {
    let q = json!({
        "kind": "instruments",
        "strategy": {"id": strategy, "version": 1},
        "parameters": {"w": 5},
        "period": {"from": "2025-01-06", "to": TO},
        "commission_rate": 0.001,
        "slippage_bps": 5.0,
        "top": 100,
    });
    let instruments = compile(&q, &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let answer = run_with(view, &instruments, &scratch.path().join("run"), &|stage| {
        compile(stage, &resolve)
    })
    .unwrap();
    (answer, started.elapsed().as_secs_f64())
}

/// A market chosen gives that market's instruments, and the three markets give the whole:
/// none left out and none twice.
#[test]
fn a_chosen_market_is_that_market_and_the_three_are_the_whole() {
    let (_dir, mut view, _) = world([6, 5, 4]);
    let count = |answer: &Value, key: &str| answer["instruments"][key].as_u64().unwrap();
    let all = ask(&mut view, "all").0;
    let parts: Vec<Value> = ["p", "s", "g"].map(|id| ask(&mut view, id).0).to_vec();
    for key in ["qualified_at_peak", "traded"] {
        let sum: u64 = parts.iter().map(|part| count(part, key)).sum();
        assert_eq!(sum, count(&all, key), "{key}");
    }
    assert_eq!(count(&all, "qualified_at_peak"), 15);
    assert_eq!(count(&parts[0], "qualified_at_peak"), 6);
    assert_eq!(count(&parts[2], "qualified_at_peak"), 4);
}

fn quantiles(values: &mut [f64], at: &[f64]) -> Vec<f64> {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    at.iter()
        .map(|p| values[((values.len() - 1) as f64 * p).round() as usize])
        .collect()
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma) * (x - ma);
        bb += (y - mb) * (y - mb);
    }
    ab / (aa * bb).sqrt()
}

/// The daily log returns of every instrument, by market: `returns[m][k]` of instrument k.
fn returns(counts: [usize; 3]) -> Vec<Vec<Vec<f64>>> {
    let (from, to) = (Date::parse(FROM).unwrap(), Date::parse(TO).unwrap());
    let (daily, ..) = responses(from, to, counts);
    let mut by_code: std::collections::BTreeMap<String, Vec<f64>> = Default::default();
    for row in daily["data"].as_array().unwrap() {
        by_code
            .entry(row["Code"].as_str().unwrap().to_owned())
            .or_default()
            .push(row["C"].as_f64().unwrap());
    }
    let mut out = vec![Vec::new(), Vec::new(), Vec::new()];
    for (code, closes) in by_code {
        let market = MARKETS
            .iter()
            .position(|m| m.letter == code.chars().next().unwrap())
            .unwrap();
        out[market].push(closes.windows(2).map(|w| (w[1] / w[0]).ln()).collect());
    }
    out
}

#[test]
#[ignore = "prints the script of the one Strategy"]
fn script_of_the_strategy() {
    for markets in ["", " markets 111", " markets 112", " markets 113"] {
        println!("--- {markets:?}\n{}", lift(&definition(markets)));
    }
}

#[test]
#[ignore = "a measure: prints what is looked at on a world of WORLD=n1,n2,n3 instruments"]
fn measure() {
    let counts: [usize; 3] = std::env::var("WORLD")
        .ok()
        .map(|text| {
            let n: Vec<usize> = text.split(',').map(|n| n.parse().unwrap()).collect();
            [n[0], n[1], n[2]]
        })
        .unwrap_or([40, 40, 40]);
    println!("world {counts:?}, seed {}", qrp_data::synthetic_world::SEED);

    // The daily returns.
    let started = Instant::now();
    let by_market = returns(counts);
    println!("returns made in {:.2}s", started.elapsed().as_secs_f64());
    let at = [
        0.0, 0.001, 0.01, 0.05, 0.25, 0.5, 0.75, 0.95, 0.99, 0.999, 1.0,
    ];
    println!("quantiles of the daily log return at {at:?}");
    let all: Vec<f64> = by_market.iter().flatten().flatten().copied().collect();
    for (name, set) in [("all", all.clone())].into_iter().chain((0..3).map(|m| {
        (
            MARKETS[m].name,
            by_market[m].iter().flatten().copied().collect::<Vec<f64>>(),
        )
    })) {
        let mut set = set;
        let q: Vec<String> = quantiles(&mut set, &at)
            .iter()
            .map(|x| format!("{x:+.4}"))
            .collect();
        let sd = (set.iter().map(|x| x * x).sum::<f64>() / set.len() as f64).sqrt();
        let kurt = set.iter().map(|x| x.powi(4)).sum::<f64>() / set.len() as f64 / sd.powi(4);
        let limit = set.iter().filter(|x| x.abs() > 0.19).count();
        println!(
            "  {name}: n={} sd={sd:.4} kurtosis={kurt:.2} |r|>0.19:{limit}  {}",
            set.len(),
            q.join(" ")
        );
    }
    // How much they move together: the correlation of every pair (and by pairs inside a market
    // and between two).
    let flat: Vec<(usize, &Vec<f64>)> = by_market
        .iter()
        .enumerate()
        .flat_map(|(m, set)| set.iter().map(move |r| (m, r)))
        .collect();
    let (mut within, mut between) = (Vec::new(), Vec::new());
    let stride = (flat.len() / 200).max(1);
    for (i, (ma, a)) in flat.iter().enumerate().step_by(stride) {
        for (mb, b) in flat.iter().skip(i + 1) {
            let c = correlation(a, b);
            if ma == mb {
                within.push(c)
            } else {
                between.push(c)
            }
        }
    }
    let at5 = [0.0, 0.05, 0.25, 0.5, 0.75, 0.95, 1.0];
    for (name, mut set) in [("inside a market", within), ("between markets", between)] {
        let q: Vec<String> = quantiles(&mut set, &at5)
            .iter()
            .map(|x| format!("{x:+.3}"))
            .collect();
        println!(
            "pair correlation, {name} (n={}, mean {:+.3}): {}",
            set.len(),
            mean(&set),
            q.join(" ")
        );
    }
    // Periodicity: the autocorrelation of the cross-section mean return and of the mean
    // absolute return at the lags 1..130.
    let sessions = flat[0].1.len();
    let level: Vec<f64> = (0..sessions)
        .map(|t| mean(&flat.iter().map(|(_, r)| r[t]).collect::<Vec<_>>()))
        .collect();
    let width: Vec<f64> = (0..sessions)
        .map(|t| mean(&flat.iter().map(|(_, r)| r[t].abs()).collect::<Vec<_>>()))
        .collect();
    for (name, series) in [("mean return", &level), ("mean |return|", &width)] {
        let acf: Vec<f64> = (1..=130)
            .map(|k| correlation(&series[..sessions - k], &series[k..]))
            .collect();
        let mut order: Vec<usize> = (0..acf.len()).collect();
        order.sort_by(|a, b| acf[*b].abs().partial_cmp(&acf[*a].abs()).unwrap());
        let top: Vec<String> = order[..5]
            .iter()
            .map(|k| format!("lag{}:{:+.3}", k + 1, acf[*k]))
            .collect();
        println!(
            "autocorrelation of the {name}: lag 85 {:+.3}; the largest five {}",
            acf[84],
            top.join(" ")
        );
    }

    // The runs.
    let (_dir, mut view, made) = world(counts);
    println!("generated and stored in {made:.2}s");
    for id in ["all", "p", "s", "g"] {
        for round in ["first", "again"] {
            let (answer, seconds) = ask(&mut view, id);
            if round == "again" {
                println!("{id} {round}: {seconds:.2}s");
                continue;
            }
            let hist: Vec<u64> = answer["e"]["histogram"]
                .as_array()
                .map(|h| h.iter().map(|b| b["count"].as_u64().unwrap_or(0)).collect())
                .unwrap_or_default();
            println!(
                "{id} {round}: {seconds:.2}s instruments {} trades {} e {}",
                answer["instruments"],
                answer["trades"],
                answer["e"]
                    .to_string()
                    .chars()
                    .take(600)
                    .collect::<String>()
            );
            println!("   histogram {hist:?}");
            let cases = answer["worst"].as_array().unwrap().len();
            println!("   cases listed {cases}");
        }
    }
}

fn peak_memory() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.starts_with("VmHWM"))
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// The runs on a world that is already stored (`make_demo --world … <dir>`, `WORLD_DIR=<dir>`):
/// the time of each run (the first and again), the memory, and that the markets sum to the
/// whole. Stage 2 of 旧Issue 2215 (thousands of instruments).
#[test]
#[ignore = "a measure: WORLD_DIR=<a world made by make_demo --world>"]
fn measure_stored_world() {
    let dir = std::path::PathBuf::from(std::env::var("WORLD_DIR").expect("WORLD_DIR"));
    let started = Instant::now();
    let mut view = DataPlane::new(&dir).open_view().unwrap();
    println!("opened in {:.3}s", started.elapsed().as_secs_f64());
    println!("memory after opening: {}", peak_memory());
    let mut sums = std::collections::BTreeMap::<&str, u64>::new();
    let mut whole = std::collections::BTreeMap::<&str, u64>::new();
    for id in ["all", "p", "s", "g"] {
        let (answer, first) = ask(&mut view, id);
        let (_, again) = ask(&mut view, id);
        println!(
            "{id}: first {first:.2}s, again {again:.2}s, instruments {} trades {}",
            answer["instruments"], answer["trades"]["total"]
        );
        println!(
            "   e median/above_1: {} / {}",
            answer["e"]["distribution"], answer["e"]["above_1"]
        );
        let hist: Vec<u64> = answer["e"]["histogram"]
            .as_array()
            .map(|h| h.iter().map(|b| b["count"].as_u64().unwrap_or(0)).collect())
            .unwrap_or_default();
        println!("   histogram {hist:?}");
        for key in ["qualified_at_peak", "traded", "never_entered"] {
            let n = answer["instruments"][key].as_u64().unwrap();
            *(if id == "all" { &mut whole } else { &mut sums })
                .entry(key)
                .or_default() += n;
        }
        let listed =
            answer["worst"].as_array().unwrap().len() + answer["best"].as_array().unwrap().len();
        println!("   cases listed (worst+best) {listed}");
        println!("   memory so far: {}", peak_memory());
    }
    println!("the three markets summed {sums:?}; the whole {whole:?}");
    assert_eq!(sums, whole, "none left out, none twice");
}
