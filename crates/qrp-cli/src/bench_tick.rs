//! The bench of the path from a rate to a signal written down (`quantsdig bench --bench
//! fx-tick-1`, docs/spec/runtime.md §1): what this machine takes, inside itself, from a rate
//! handed to the receiver of the live rates to the signals of the bar that rate finished
//! being written.
//!
//! It goes the way the Service goes: [`crate::fx_live::FxLive::quote`] finishes the bar of the
//! minute before, the one told of the finished bar starts a thread, and that thread looks at
//! the signals ([`crate::fx_watch::live_bar`]). All of it is in the run's own temporary
//! directory: the bars of the currency bench ([`crate::bench_fx`]), a Strategy made up here
//! (the same cross of two means) bound to the pair with its signal on, and rates made up
//! here. No home is read, no provider is asked, and nothing is sent anywhere. The rates and
//! the calls are invented and say nothing about a market.

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use crate::bench_fx::Step;

/// The name a result carries: what was measured. Another problem gets another name.
pub const NAME: &str = "fx-tick-1";
const PAIR: &str = "USD_JPY";
/// The bars finished one after another, each by the first rate of the next minute.
const MINUTES: usize = 120;
/// The first of them are not counted in the middle value: what is read once is read there.
const WARM: usize = 5;
const MINUTE_MS: i64 = 60_000;
/// The Strategy whose signals are looked at: a cross of two means on the bars of five
/// minutes (some 226 thousand of them in three years), long and short.
const SCRIPT: &str = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\n\
fast = rolling_mean(m.close, 3)\n\
slow = rolling_mean(m.close, 12)\n\
entry(fast > slow & lag(fast, 1) <= lag(slow, 1))\n\
exit(fast < slow)\n\
entry(fast < slow & lag(fast, 1) >= lag(slow, 1), side = short)\n\
exit(fast > slow, side = short)\n";
/// The stages a judgement counts itself (`fx_signals`' `stages_ms`), in the order they go.
const STAGES: [&str; 6] = ["query", "view", "tail", "bars", "columns", "rules"];

fn utc_text(ms: i64) -> String {
    let day = qrp_data::Date(ms.div_euclid(86_400_000) as i32);
    let of_day = ms.rem_euclid(86_400_000);
    format!(
        "{day}T{:02}:{:02}:{:02}.{:03}Z",
        of_day / 3_600_000,
        of_day / 60_000 % 60,
        of_day / 1000 % 60,
        of_day % 1000
    )
}

/// The rate of minute `n`, as text: a count of 0.001 that goes up and down by [`SWING`]
/// every [`WAVE`] minutes, with a hashed step on it, so that the means cross and calls are
/// written in the bars measured.
fn rate(n: usize) -> (String, String) {
    const WAVE: i64 = 60;
    const SWING: i64 = 600;
    let at = n as i64 % WAVE;
    let wave = if at < WAVE / 2 { at } else { WAVE - at } * SWING / (WAVE / 2);
    let hash = (n as u64 ^ 0x5144_5449_434B_3031).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let level = 150_000 + wave + ((hash >> 40) % 41) as i64 - 20;
    let text = |count: i64| format!("{}.{:03}", count / 1000, count % 1000);
    (text(level), text(level + 2))
}

fn middle(sorted: &[f64], part: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted[((sorted.len() - 1) as f64 * part).round() as usize]
}

fn sorted(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    values
}

/// FNV-1a of `text`, as 16 hex digits.
fn fnv(text: &str) -> String {
    let hash = text.bytes().fold(0xCBF2_9CE4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
    });
    format!("{hash:016x}")
}

/// Measures the path over the bars the Data Plane of `root` holds (`years` of them, made
/// before): [`MINUTES`] bars finished one after another, the time of each from the rate
/// handed in to its signals looked at and written, and where the time went.
pub fn signals(root: &Path, years: usize, told: &mut dyn FnMut(Step)) -> Result<Value, String> {
    let failed = |response: crate::http::Response| {
        format!(
            "{}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        )
    };
    let view = qrp_data::DataPlane::new(root)
        .open_view()
        .map_err(|e| e.to_string())?;
    let (bars, _, last) = view
        .fx_bar_m1_coverage()
        .ok_or_else(|| "the bars were not made".to_owned())?;
    drop(view);
    // The first minute after the bars the market is open in.
    let mut begin = (i64::from(last.0) + 1) * 86_400_000;
    while crate::fx_live::closed_for_the_weekend(begin) {
        begin += MINUTE_MS;
    }
    let saved = qrp_strategy::StrategyStore::new(root)
        .save(None, "bench", SCRIPT, &utc_text(begin))
        .map_err(|e| e.to_string())?;
    let previews = Arc::new(crate::features::Previews::new(
        qrp_data::schedule::Scheduler::for_host(),
    ));
    // Bound with the signal on: the bars the view holds are judged once here, as when a
    // person turns a signal on.
    let on = json!({"human_confirmed": true, "version": saved.version, "signal": true});
    let started = Instant::now();
    crate::fx_watch::put(root, &previews, (PAIR, &saved.strategy_id), &on, begin)
        .map_err(failed)?;
    let bound_ms = started.elapsed().as_secs_f64() * 1e3;

    let clock = Arc::new(AtomicI64::new(begin));
    let live = {
        let clock = Arc::clone(&clock);
        crate::fx_live::FxLive::with_clock(root, Box::new(move || clock.load(Ordering::Relaxed)))
    };
    // As the Service: the one told of a finished bar only hands it on.
    let handed: Arc<Mutex<Option<crate::fx_live::Closing>>> = Arc::default();
    {
        let handed = Arc::clone(&handed);
        live.on_finished(Box::new(move |_, closing| {
            *handed.lock().unwrap_or_else(|e| e.into_inner()) = Some(closing);
        }));
    }
    let (mut runs, mut handing) = (Vec::new(), Vec::new());
    for n in 0..=MINUTES {
        // The first rate of minute `n`, a quarter of a second into it, here 5 ms later.
        let at = begin + n as i64 * MINUTE_MS + 250;
        clock.store(at + 5, Ordering::Relaxed);
        let (bid, ask) = rate(n);
        let event = qrp_provider::protocol::Event {
            event: "market.quote".to_owned(),
            epoch: "bench".to_owned(),
            seq: n as u64,
            at: utc_text(at + 3),
            data: json!({"symbol": PAIR, "bid": bid, "ask": ask, "t": utc_text(at)}),
        };
        let started = Instant::now();
        live.quote("bench", &event);
        let handed_ms = started.elapsed().as_secs_f64() * 1e3;
        let closing = handed.lock().unwrap_or_else(|e| e.into_inner()).take();
        // The first rate finishes no bar: there is none before it.
        let Some(closing) = closing else {
            continue;
        };
        let looked = {
            let (root, previews, live) =
                (root.to_path_buf(), Arc::clone(&previews), Arc::clone(&live));
            std::thread::spawn(move || {
                crate::fx_watch::live_bar(&root, &previews, &live, PAIR, Some(closing));
            })
        };
        looked
            .join()
            .map_err(|_| "the look at the signals failed".to_owned())?;
        let ms = started.elapsed().as_secs_f64() * 1e3;
        runs.push(ms);
        handing.push(handed_ms);
        told(Step::Run { n, of: MINUTES, ms });
    }
    if runs.len() != MINUTES {
        return Err(format!("{} of {MINUTES} bars were finished", runs.len()));
    }

    // What the judgements said of themselves (the currency log of this run's directory).
    let mut lines = Vec::new();
    let log = root.join("fx").join("log");
    for file in std::fs::read_dir(&log).map_err(|e| format!("read {}: {e}", log.display()))? {
        let path = file.map_err(|e| e.to_string())?.path();
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        lines.extend(
            text.lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok()),
        );
    }
    let judged: Vec<&Value> = lines
        .iter()
        .filter(|l| l["event"] == "fx_signals" && l["trigger"] == "live")
        .collect();
    let paths = lines.iter().filter(|l| l["event"] == "fx_path").count();
    if judged.len() != MINUTES || paths != MINUTES {
        return Err(format!(
            "{} judgements and {paths} paths were written of {MINUTES} bars",
            judged.len()
        ));
    }
    let written = crate::fx_watch::recorded(root, PAIR, &saved.strategy_id);
    let calls: Vec<Value> = written
        .iter()
        .map(|call| json!([call.entry, call.side, call.decided, call.reason]))
        .collect();

    let counted = &runs[WARM..];
    let all = sorted(counted.to_vec());
    let median = middle(&all, 0.5);
    let of_stage = |name: &str| {
        middle(
            &sorted(
                judged[WARM..]
                    .iter()
                    .filter_map(|l| l["stages_ms"][name].as_f64())
                    .collect(),
            ),
            0.5,
        )
    };
    let mut steps =
        vec![json!({"name": "bar", "ms": middle(&sorted(handing[WARM..].to_vec()), 0.5)})];
    steps.extend(
        STAGES
            .iter()
            .map(|name| json!({"name": name, "ms": of_stage(name)})),
    );
    let named: f64 = steps.iter().filter_map(|step| step["ms"].as_f64()).sum();
    steps.push(json!({"name": "other", "ms": (median - named).max(0.0)}));
    let last_judged = judged[MINUTES - 1];
    Ok(json!({
        "bench": NAME,
        "years": years,
        "bars": bars,
        "frame": "m5",
        "frame_bars": last_judged["frame_bars"],
        "signals": MINUTES,
        "samples": counted.len(),
        "calls": calls.len(),
        "digest": fnv(&Value::Array(calls).to_string()),
        "bound_ms": bound_ms,
        "first_ms": runs[0],
        "runs_ms": runs,
        "best_ms": all[0],
        "median_ms": median,
        "p95_ms": middle(&all, 0.95),
        "steps": steps,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The calls of thirty days of the bars and the rates after them.
    const CALLS: usize = 3;
    const DIGEST: &str = "53df2ecc5ec2de4d";

    /// Thirty days of the bars: every bar finished is judged and written of, and the calls
    /// are the same everywhere (the rates and the bars are made of integers).
    #[test]
    fn the_bars_finished_are_judged_one_after_another_with_the_same_calls_everywhere() {
        let dir = tempfile::tempdir().unwrap();
        let made = crate::bench_fx::make(dir.path(), 30).unwrap();
        let mut told = 0;
        let report = signals(dir.path(), 0, &mut |_| told += 1).unwrap();
        assert_eq!(report["bench"], NAME);
        assert_eq!(report["bars"], made);
        assert_eq!((told, &report["signals"]), (MINUTES, &json!(MINUTES)));
        assert_eq!(report["runs_ms"].as_array().unwrap().len(), MINUTES);
        assert_eq!(report["samples"], MINUTES - WARM);
        assert_eq!(
            (&report["calls"], &report["digest"]),
            (&json!(CALLS), &json!(DIGEST)),
            "{report}"
        );
        let names: Vec<&str> = report["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "bar", "query", "view", "tail", "bars", "columns", "rules", "other"
            ]
        );
        assert!(report["median_ms"].as_f64().unwrap() > 0.0);
        // The same text as a provider's: the receiver reads the times back.
        assert_eq!(utc_text(1_546_473_660_250), "2019-01-03T00:01:00.250Z");
    }
}
