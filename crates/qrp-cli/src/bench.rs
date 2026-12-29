//! `quantsdig bench` (docs/spec/runtime.md §1, docs/spec/verification.md §3.5.1): measures
//! this machine with the currency benchmark ([`crate::bench_fx`]) over synthetic bars it makes
//! in a temporary directory of its own and removes. It needs no home, no data and no
//! contract, reads nothing of a home, and sends nothing: it prints what it measured.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::bench_fx;
use crate::bench_tick;
use crate::error::{Error, Result};

/// The years of the bars a run of `name` is over: one period a bench, so that every result
/// of a bench is set beside the others (a run that names other years only measures, and
/// says so). The single trial is over 3
/// years (some 1.13 million bars, more than a processor's cache holds); the grid, which is
/// not offered yet, over 1.
pub fn years_of(name: &str) -> usize {
    if name == bench_fx::NAME_MT { 1 } else { 3 }
}

/// The word this binary runs the measure under (main.rs `BENCH_ARG`).
const BENCH_COMMAND: &str = "bench";
/// Not for a person: the bars alone are made in the directory that follows ([`make_apart`]).
const MAKE: &str = "--make";
pub const USAGE: &str = "usage: quantsdig bench [--json] [--progress]";
/// What is offered to measure (the screen's choices), and what `--bench` takes: the single
/// trial, the path from a rate to a signal written down ([`bench_tick`]), and the grid of
/// 64 trials on the threads a sweep works on.
pub const BENCHES: [&str; 3] = [bench_fx::NAME, bench_tick::NAME, bench_fx::NAME_MT];
/// The ones of [`BENCHES`] whose result can be sent: every one (2026-12-19; the body sent
/// is its own of each, `bench_send::body_of`).
pub const SENDABLE: [&str; 3] = BENCHES;

/// The temporary directory of one run, removed when the run ends (also when it fails).
struct Scratch(PathBuf);

impl Scratch {
    /// A directory this run alone made: an existing one is not taken.
    fn new() -> Result<Self> {
        // The Service runs one after another in one process: each run has a number of its own.
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("quantsdig-bench-{}-{run}", std::process::id()));
        std::fs::create_dir(&dir)
            .map_err(|error| Error::Io(format!("create {}", dir.display()), error))?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!("quantsdig: remove {}: {error}", self.0.display());
        }
    }
}

/// The processor's name as the system gives it, or nothing where it gives none.
fn cpu() -> Option<String> {
    let name = if cfg!(target_os = "linux") {
        let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
        text.lines()
            .find(|line| line.starts_with("model name"))
            .and_then(|line| line.split_once(':'))
            .map(|(_, name)| name.to_owned())?
    } else if cfg!(target_os = "macos") {
        let output = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .output()
            .ok()?;
        String::from_utf8(output.stdout).ok()?
    } else {
        std::env::var("PROCESSOR_IDENTIFIER").ok()?
    };
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// What the machine runs on as a run begins (2026-12-20: a Mac on battery in Low Power Mode
/// measured about half of what it did on the charger): `source` is "ac" or "battery", and
/// `low_power` whether the system's power saving is on (macOS Low Power Mode, Windows battery
/// saver, Linux's "low-power" platform profile). Either is null where the system does not say.
/// Shown beside a result; not part of what is sent (`bench_send::body_of` names its keys).
pub fn power() -> Value {
    let (source, low_power) = power_now();
    json!({ "source": source, "low_power": low_power })
}

#[cfg(target_os = "macos")]
fn power_now() -> (Option<&'static str>, Option<bool>) {
    let pmset = |args: &[&str]| {
        std::process::Command::new("/usr/bin/pmset")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
    };
    (
        pmset(&["-g", "batt"]).as_deref().and_then(mac_source),
        pmset(&["-g"]).as_deref().and_then(mac_low_power),
    )
}

#[cfg(windows)]
fn power_now() -> (Option<&'static str>, Option<bool>) {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: a place for the one status asked for.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return (None, None);
    }
    windows_power(status.ACLineStatus, status.SystemStatusFlag)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn power_now() -> (Option<&'static str>, Option<bool>) {
    let supplies = std::fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .flatten();
    let read = |dir: &Path, name: &str| {
        std::fs::read_to_string(dir.join(name))
            .map(|t| t.trim().to_owned())
            .unwrap_or_default()
    };
    let found: Vec<(String, String, String)> = supplies
        .map(|e| {
            let dir = e.path();
            (
                read(&dir, "type"),
                read(&dir, "online"),
                read(&dir, "status"),
            )
        })
        .collect();
    let profile = std::fs::read_to_string("/sys/firmware/acpi/platform_profile").ok();
    (
        linux_source(&found),
        profile.map(|p| p.trim() == "low-power"),
    )
}

/// [`power`] in words, for the text a run prints.
fn power_text(power: &Value) -> String {
    let source = match power["source"].as_str() {
        Some("ac") => "on the charger",
        Some("battery") => "on battery",
        _ => "power source not known",
    };
    let saving = match power["low_power"].as_bool() {
        Some(true) => "low power mode on",
        Some(false) => "low power mode off",
        None => "low power mode not known",
    };
    format!("{source}, {saving}")
}

/// `pmset -g batt`'s first line: "Now drawing from 'AC Power'" or "'Battery Power'".
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn mac_source(text: &str) -> Option<&'static str> {
    let line = text.lines().find(|l| l.contains("drawing from"))?;
    if line.contains("'AC Power'") {
        Some("ac")
    } else if line.contains("'Battery Power'") {
        Some("battery")
    } else {
        None
    }
}

/// `pmset -g`'s setting in use: `lowpowermode 1`, or `powermode` (1 low power, 0 automatic,
/// 2 high power) on Macs that offer the three.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn mac_low_power(text: &str) -> Option<bool> {
    let value = |key: &str| {
        text.lines().find_map(|l| {
            let mut words = l.split_whitespace();
            (words.next() == Some(key))
                .then(|| words.next())
                .flatten()
                .map(str::to_owned)
        })
    };
    value("lowpowermode")
        .or_else(|| value("powermode"))
        .map(|v| v == "1")
}

/// `GetSystemPowerStatus`: ACLineStatus 1 on the charger, 0 on battery, 255 not known;
/// SystemStatusFlag 1 while battery saver is on.
#[cfg_attr(not(any(test, windows)), allow(dead_code))]
fn windows_power(ac_line: u8, status_flag: u8) -> (Option<&'static str>, Option<bool>) {
    let source = match ac_line {
        1 => Some("ac"),
        0 => Some("battery"),
        _ => None,
    };
    (source, Some(status_flag == 1))
}

/// The supplies in /sys/class/power_supply (type, online, status): on the charger when a
/// mains (or USB) one is online, on battery when none is and there is a battery; null
/// without either (a virtual machine or a container: a desktop with no battery says nothing).
#[cfg_attr(
    not(any(test, not(any(target_os = "macos", windows)))),
    allow(dead_code)
)]
fn linux_source(supplies: &[(String, String, String)]) -> Option<&'static str> {
    let any = |kind: &str| supplies.iter().any(|(t, _, _)| t == kind);
    if supplies
        .iter()
        .any(|(t, online, _)| (t == "Mains" || t == "USB") && online == "1")
    {
        Some("ac")
    } else if any("Battery") {
        // A battery and no charger online (or a battery that says it discharges).
        Some("battery")
    } else {
        None
    }
}

/// Makes the bars of `years` in `dir` in a child process of this binary (`bench --make <dir>
/// --years N`) and counts them. What making them allocates ends with the child: an allocator
/// that keeps what was freed (macOS's, some 100 MB of it) does not carry it into the runs.
fn make_apart(dir: &Path, years: usize) -> Result<u64> {
    let exe = std::env::current_exe().map_err(|e| Error::Io("find this binary".into(), e))?;
    let output = std::process::Command::new(exe)
        .arg(BENCH_COMMAND)
        .arg(MAKE)
        .arg(dir)
        .args(["--years", &years.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| Error::Io("start the making of the bars".into(), e))?;
    let made = String::from_utf8_lossy(&output.stdout).trim().parse().ok();
    made.filter(|_| output.status.success())
        .ok_or_else(|| Error::Op("the bars were not made".into()))
}

/// What one run measured, with what it ran on: the form a result is kept and compared in.
fn measure(
    name: &str,
    years: usize,
    sizes: bench_fx::Sizes,
    build: Option<String>,
    told: &mut dyn FnMut(bench_fx::Step),
) -> Result<Value> {
    let scratch = Scratch::new()?;
    // The peak this process had reached as the run begins: the run's own is told only when it went past it.
    let peak_before = qrp_data::peak_rss::peak_rss_bytes();
    // As the run begins: what it ran on, not what the machine came to after it.
    let power_at_start = power();
    let started = std::time::Instant::now();
    let made = make_apart(&scratch.0, years)?;
    let generate_ms = started.elapsed().as_secs_f64() * 1e3;
    told(bench_fx::Step::Bars(made));
    // The bars are there: the runs make none, and their own word of the bars is left out.
    let mut report = if name == bench_tick::NAME {
        bench_tick::signals(&scratch.0, years, told)
    } else {
        bench_fx::sma(&scratch.0, name, years, sizes, &mut |step| {
            if !matches!(step, bench_fx::Step::Bars(_)) {
                told(step);
            }
        })
    }
    .map_err(Error::Op)?;
    report["generated"] = json!(true);
    report["generate_ms"] = json!(generate_ms);
    report["build"] = json!(build);
    report["os"] = json!(std::env::consts::OS);
    report["arch"] = json!(std::env::consts::ARCH);
    if let Value::Object(machine) = machine() {
        for (key, value) in machine {
            report[key.as_str()] = value;
        }
    }
    report["power"] = power_at_start;
    let official = years == years_of(name) && sizes == bench_fx::Sizes::default();
    report["answer_check"] = answer_check(name, official, &report["digest"]);
    if let Value::Object(peak) = peak_memory(peak_before, qrp_data::peak_rss::peak_rss_bytes()) {
        for (key, value) in peak {
            report[key.as_str()] = value;
        }
    }
    Ok(report)
}

/// The digests of the answers of the official runs (a bench over its own years, with the sizes
/// of the engine), pinned with the version: the synthetic bars, the trades and the digest are the same on
/// every machine, so a run that gives another digest is not the answer of this version (旧Issue 1993, stage A).
/// A change of one of these is a change of a result or of the bars, made on purpose with the same
/// PR that says so. They are the digests of [`years_of`] years of each bench.
const REFERENCES: [(&str, &str); 3] = [
    (bench_fx::NAME, "a8ac9e10b31d5f6d"),
    (bench_tick::NAME, "156daca7d6e7e31d"),
    (bench_fx::NAME_MT, "ec13a2f2574fffd2"),
];

/// The generation of [`REFERENCES`]: part of the `reference_id` of a record.
const REFERENCE_GENERATION: u32 = 1;

/// What a run's digest was set beside (旧Issue 1993): stage A is the digest pinned with this version, not an
/// independent implementation, so a `match` says "the same as the version's reference", not "correct".
/// A run that is not an official one (other years, sizes of its own) has no reference and is `not_checked`.
fn answer_check(name: &str, official: bool, digest: &Value) -> Value {
    let reference = REFERENCES
        .iter()
        .find(|(bench, _)| *bench == name)
        .map(|(_, digest)| *digest);
    let (status, reason, reference_digest) = match (official, reference, digest.as_str()) {
        (false, _, _) => (
            "not_checked",
            Some("measure only: not the bench's own years or sizes"),
            None,
        ),
        (true, None, _) => ("not_checked", Some("the bench has no pinned digest"), None),
        (true, Some(_), None) => ("not_checked", Some("the run gave no digest"), reference),
        (true, Some(pinned), Some(got)) if got == pinned => ("match", None, reference),
        (true, Some(_), Some(_)) => ("mismatch", None, reference),
    };
    json!({
        "status": status,
        "stage": "A",
        "reference": "pinned-digest",
        "reference_id": format!("{name}/pinned-{REFERENCE_GENERATION}"),
        "reference_digest": reference_digest,
        "not_checked_reason": reason,
    })
}

/// The peak memory of a run (旧Issue 1994): the peak resident set of this process (the peak
/// physical footprint on macOS, the peak working set on Windows), in megabytes of 10^6 bytes. The bars are
/// made in a process of their own, so they are not in it. The peak of a process only goes up: when the run did
/// not go past what the process had held before it (a Service that ran something heavier), the run's own is not
/// known and is not made up (`null` and the reason).
fn peak_memory(before: std::io::Result<u64>, after: std::io::Result<u64>) -> Value {
    let metric = if cfg!(target_os = "macos") {
        "peak_physical_footprint"
    } else if cfg!(windows) {
        "peak_working_set"
    } else {
        "peak_rss"
    };
    let (mb, reason) = match (before, after) {
        (_, Err(error)) => (None, Some(format!("not measured on this system: {error}"))),
        (Ok(before), Ok(after)) if after <= before => (
            None,
            Some("the process had held as much before the run began".to_owned()),
        ),
        (_, Ok(after)) => (Some((after as f64 / 1e5).round() / 10.0), None),
    };
    json!({
        "peak_memory_mb": mb,
        "peak_memory_metric": metric,
        "peak_memory_not_measured": reason,
    })
}

/// The machine a run measures: shown before the first run too.
pub fn machine() -> Value {
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpu": cpu(),
        "threads": std::thread::available_parallelism().map_or(0, usize::from),
    })
}

/// The runs the screen starts (`POST /api/bench`, docs/spec/runtime.md §1): one at a time, each
/// in a child process of this binary (`bench --years N --json --progress`), so the run's memory
/// (some 370 MB of peak RSS for 6 years on macOS) is not added to the Service's and is all given back when it ends.
/// Nothing is kept past the Service: the screen keeps its results.
#[derive(Default)]
pub struct Runs(Arc<Mutex<RunState>>);

#[derive(Default)]
struct RunState {
    /// The run going on: its years, when it began (milliseconds since the epoch) and the last
    /// step it told (`--progress`).
    running: Option<(&'static str, usize, u64, Value)>,
    /// When the last run ended (milliseconds since the epoch) and its report, or why it failed.
    last: Option<(u64, std::result::Result<Value, String>)>,
    /// When the last run that ended well of each bench ended, and its report: a run of
    /// another bench after it does not take it away. One of each of [`BENCHES`] at most.
    kept: Vec<(u64, Value)>,
}

impl RunState {
    /// Keeps `report`, of a run that ended well at `ended`, as the last of its bench.
    fn keep(&mut self, ended: u64, report: &Value) {
        if BENCHES.iter().any(|name| report["bench"] == *name) {
            self.kept.retain(|(_, old)| old["bench"] != report["bench"]);
            self.kept.push((ended, report.clone()));
        }
    }
}

impl Runs {
    /// Starts a run of `name` (one of [`BENCHES`]), unless one is going on (then
    /// `Ok(false)`).
    pub fn start(&self, name: &'static str) -> std::result::Result<bool, String> {
        let years = years_of(name);
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.running.is_some() {
            return Ok(false);
        }
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let child = std::process::Command::new(exe)
            .args([BENCH_COMMAND, "--bench", name, "--json", "--progress"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| error.to_string())?;
        state.running = Some((name, years, crate::clock::now_millis(), Value::Null));
        let shared = Arc::clone(&self.0);
        std::thread::spawn(move || follow(child, &shared));
        Ok(true)
    }

    /// Whether a run is going on.
    pub fn is_running(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .running
            .is_some()
    }

    /// The report of the last run of `bench` that ended well.
    pub fn last_of(&self, bench: &str) -> Option<Value> {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state
            .kept
            .iter()
            .find(|(_, report)| report["bench"] == bench)
            .map(|(_, report)| report.clone())
    }

    /// A run that ended well with `report`, for a test of what reads the last run.
    #[cfg(test)]
    pub fn put_last(&self, report: Value) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.keep(0, &report);
        state.last = Some((0, Ok(report)));
    }

    /// What the screen shows: the run going on, the last one's report or error, the machine.
    pub fn state(&self) -> Value {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (report, error) = match &state.last {
            Some((_, Ok(report))) => (report.clone(), Value::Null),
            Some((_, Err(error))) => (Value::Null, json!(error)),
            None => (Value::Null, Value::Null),
        };
        let mut shown = json!({
            "running": state.running.as_ref().map(|(bench, years, since, step)| {
                json!({"bench": bench, "years": years, "since": since, "step": step})
            }),
            "last": report,
            "error": error,
            "ended": state.last.as_ref().map(|(ended, _)| ended),
            "last_by_bench": state
                .kept
                .iter()
                .filter_map(|(ended, report)| {
                    Some((
                        report["bench"].as_str()?.to_owned(),
                        json!({"ended_at": ended, "report": report}),
                    ))
                })
                .collect::<serde_json::Map<_, _>>(),
            "machine": machine(),
            "max_years": years_of(BENCHES[0]),
            "benches": BENCHES,
            "sendable": SENDABLE,
            "bench_years": BENCHES
                .iter()
                .map(|name| {
                    let years = years_of(name);
                    (
                        (*name).to_owned(),
                        json!({"min": years, "max": years, "default": years}),
                    )
                })
                .collect::<serde_json::Map<_, _>>(),
        });
        // The power now, as the screen waits to measure: not asked while a run goes (asking
        // starts a process on macOS, which the run would share the machine with).
        let running = state.running.is_some();
        drop(state);
        if !running {
            shown["machine"]["power"] = power();
        }
        shown
    }
}

pub fn run(args: &[&str], build: Option<String>, out: &mut dyn Write) -> Result<()> {
    let (mut years, mut as_json, mut progress) = (None, false, false);
    let mut sizes = bench_fx::Sizes::default();
    let mut name = bench_fx::NAME;
    let mut make_in = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--json" => as_json = true,
            "--progress" => progress = true,
            MAKE => {
                make_in = Some(rest.next().ok_or_else(|| Error::Op(USAGE.into()))?);
            }
            "--bench" => {
                name = rest
                    .next()
                    .and_then(|asked| BENCHES.iter().copied().find(|known| known == asked))
                    .ok_or_else(|| Error::Op(USAGE.into()))?;
            }
            "--years" => {
                years = Some(
                    rest.next()
                        .and_then(|text| text.parse::<usize>().ok())
                        .ok_or_else(|| Error::Op(USAGE.into()))?,
                );
            }
            // A run that only measures: the engine's sizes in its place.
            "--whole" => sizes.whole = true,
            "--evaluator-only" => sizes.evaluator_only = true,
            "--helpers" => {
                sizes.helpers = Some(
                    rest.next()
                        .and_then(|text| text.parse::<usize>().ok())
                        .ok_or_else(|| Error::Op(USAGE.into()))?,
                );
            }
            "--chunk-bars" | "--together-mb" | "--points" => {
                let number = rest
                    .next()
                    .and_then(|text| text.parse::<usize>().ok())
                    .filter(|number| *number > 0)
                    .ok_or_else(|| Error::Op(USAGE.into()))?;
                match *arg {
                    "--chunk-bars" => sizes.chunk_bars = Some(number),
                    "--points" => sizes.points = Some(number),
                    _ => sizes.together_bytes = Some(number.saturating_mul(1_000_000)),
                }
            }
            _ => return Err(Error::Op(USAGE.into())),
        }
    }
    // A run is over its bench's years. `--years` is of the making of the bars, or of a run
    // that measures another period: its result says so and is set beside no other.
    if let Some(dir) = make_in {
        let years = years
            .filter(|years| *years > 0)
            .ok_or(Error::Op(USAGE.into()))?;
        let made = bench_fx::make(Path::new(dir), years as i64 * 365).map_err(Error::Op)?;
        return writeln!(out, "{made}").map_err(|e| Error::Io("write the count".into(), e));
    }
    let asked = match years {
        Some(0) => return Err(Error::Op(USAGE.into())),
        Some(years) => years,
        None => years_of(name),
    };
    let measure_only = asked != years_of(name) || sizes != bench_fx::Sizes::default();
    let years = asked;
    // A line a step, written as the step ends: one who started the run reads how far it is.
    let mut failed = None;
    let report = measure(name, years, sizes, build, &mut |step| {
        if !progress || failed.is_some() {
            return;
        }
        let line = match step {
            bench_fx::Step::Bars(bars) => json!({"step": "bars", "bars": bars}),
            bench_fx::Step::Run { n, of, ms } => {
                json!({"step": "run", "n": n, "of": of, "ms": ms})
            }
        };
        failed = writeln!(out, "{line}").and_then(|()| out.flush()).err();
    })?;
    if let Some(error) = failed {
        return Err(Error::Io("write the progress".into(), error));
    }
    let mut report = report;
    if measure_only {
        report["measure_only"] = json!(true);
        if let Some(bars) = sizes.chunk_bars {
            report["chunk_bars"] = json!(bars);
        }
        if let Some(bytes) = sizes.together_bytes {
            report["together_mb"] = json!(bytes / 1_000_000);
        }
        if sizes.whole {
            report["whole"] = json!(true);
        }
        if let Some(helpers) = sizes.helpers {
            report["helpers"] = json!(helpers);
        }
        if sizes.evaluator_only {
            report["evaluator_only"] = json!(true);
        }
    }
    // The grid's report (never a body sent) says the most memory this process held.
    if measure_only || name == bench_fx::NAME_MT {
        report["peak_rss_bytes"] = json!(qrp_data::peak_rss::peak_rss_bytes().ok());
        // How the rules were worked out: from integers (a cross of two means over prices of
        // the grid) or by the evaluator, and why not from integers.
        let cross = qrp_dsl::cross_stats();
        report["integer_cross"] = json!({
            "taken": cross.taken, "cells": cross.cells, "other_form": cross.other_form,
            "off_grid": cross.off_grid, "window": cross.window, "too_large": cross.too_large,
            "short": cross.short,
        });
    }
    let text = if as_json {
        format!("{report}\n")
    } else if name == bench_tick::NAME {
        let number = |key: &str| report[key].as_f64().unwrap_or(f64::NAN);
        let text = |key: &str| report[key].as_str().unwrap_or("unknown").to_owned();
        let steps = report["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|step| {
                format!(
                    "{} {:.2}",
                    step["name"].as_str().unwrap_or("?"),
                    step["ms"].as_f64().unwrap_or(f64::NAN)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "bench: {} (from a rate handed in to the signals of the bar it finished written down, inside this machine; synthetic rates)\n\
             build: {}\n\
             machine: {} {}, {}, {} threads, {}\n\
             data: {} years, {} bars of a minute, {} bars of the frame {} (removed after the run)\n\
             result: {} calls of {} bars finished, digest {}\n\
             time: {:.2} ms in the middle of {} (95% {:.2}, best {:.2}, the first {:.2})\n\
             where it went, ms: {}\n{}",
            text("bench"),
            text("build"),
            text("os"),
            text("arch"),
            text("cpu"),
            report["threads"],
            power_text(&report["power"]),
            report["years"],
            report["bars"],
            report["frame_bars"],
            text("frame"),
            report["calls"],
            report["signals"],
            text("digest"),
            number("median_ms"),
            report["samples"],
            number("p95_ms"),
            number("best_ms"),
            number("first_ms"),
            steps,
            if measure_only {
                "measure only: not the bench's own years, so not a result to set beside others\n"
            } else {
                ""
            },
        )
    } else {
        let number = |key: &str| report[key].as_f64().unwrap_or(f64::NAN);
        let text = |key: &str| report[key].as_str().unwrap_or("unknown").to_owned();
        // Where the best run's time went, step by step.
        let steps = report["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|step| {
                format!(
                    "{} {:.0}",
                    step["name"].as_str().unwrap_or("?"),
                    step["ms"].as_f64().unwrap_or(f64::NAN)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "bench: {} (synthetic 1-minute bars of one currency pair, {})\n\
             build: {}\n\
             machine: {} {}, {}, {} threads, {}\n\
             data: {} years, {} bars (made in {:.1} s, removed after the run)\n\
             result: {} trades, digest {}\n\
             time: best {:.0} ms of 3 runs ({})\n\
             score: {:.2} million bars a second ({:.0} times the memory floor of {:.1} ms)\n{}",
            text("bench"),
            if name == bench_fx::NAME_MT {
                "64 moving-average crosses as a sweep runs them, on 4 threads at most"
            } else {
                "a moving-average cross"
            },
            text("build"),
            text("os"),
            text("arch"),
            text("cpu"),
            report["threads"],
            power_text(&report["power"]),
            report["years"],
            report["bars"],
            number("generate_ms") / 1e3,
            report["trades"],
            text("digest"),
            number("best_ms"),
            steps,
            number("bars_per_second") / 1e6,
            number("over_floor"),
            number("floor_ms"),
            if measure_only {
                "measure only: not the bench's own years or sizes, so not a result to set beside others\n"
            } else {
                ""
            },
        )
    };
    let text = if as_json {
        text
    } else {
        format!("{text}{}", checks_text(&report))
    };
    out.write_all(text.as_bytes())
        .map_err(|error| Error::Io("write the result".into(), error))
}

/// The lines of the answer's check and the peak memory of a result.
fn checks_text(report: &Value) -> String {
    let check = &report["answer_check"];
    let answer = match check["status"].as_str() {
        Some("match") => "the same as the digest pinned with this version (stage A; not a proof that it is right)".to_owned(),
        Some("mismatch") => "NOT the digest pinned with this version (stage A): set it beside no other".to_owned(),
        _ => format!(
            "not checked ({})",
            check["not_checked_reason"].as_str().unwrap_or("unknown")
        ),
    };
    let memory = match report["peak_memory_mb"].as_f64() {
        Some(mb) => format!(
            "peak {mb:.1} MB ({} of this process)",
            report["peak_memory_metric"].as_str().unwrap_or("unknown")
        ),
        None => format!(
            "not measured ({})",
            report["peak_memory_not_measured"]
                .as_str()
                .unwrap_or("unknown")
        ),
    };
    format!("answer: {answer}\nmemory: {memory}\n")
}

/// How much of what a run's child wrote to its standard error is kept, for the reason of a
/// run that failed: the end of it.
const STDERR_KEPT_BYTES: usize = 8 << 10;

/// The end of what `pipe` gives until it closes, at most [`STDERR_KEPT_BYTES`]. All of it is
/// read: a child whose pipe nobody reads stops writing once the pipe is full.
pub(crate) fn end_of(mut pipe: impl std::io::Read) -> String {
    let mut kept = std::collections::VecDeque::with_capacity(STDERR_KEPT_BYTES);
    let mut part = [0u8; 4096];
    while let Ok(read @ 1..) = pipe.read(&mut part) {
        kept.extend(&part[..read]);
        let over = kept.len().saturating_sub(STDERR_KEPT_BYTES);
        kept.drain(..over);
    }
    String::from_utf8_lossy(&Vec::from(kept)).into_owned()
}

/// Follows a run's child to its end and keeps how it ended. Its standard error is read on a
/// thread of its own while its standard output is followed: fx-tick-1 writes a log line per
/// judgement there, and read only after the output it filled the pipe and the child stood
/// still (2026-12-19, the run from the screen stopped at the 36th bar).
fn follow(mut child: std::process::Child, shared: &Mutex<RunState>) {
    let stderr = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || end_of(pipe)));
    let mut report = None;
    if let Some(stdout) = child.stdout.take() {
        for line in std::io::BufRead::lines(std::io::BufReader::new(stdout)) {
            let Ok(line) = line else { break };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("step").is_some() {
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(running) = &mut state.running {
                    running.3 = value;
                }
            } else {
                report = Some(value);
            }
        }
    }
    let stderr = stderr
        .and_then(|reading| reading.join().ok())
        .unwrap_or_default();
    let status = child.wait();
    let outcome = match (report, status) {
        (Some(report), Ok(status)) if status.success() => Ok(report),
        (_, Ok(status)) => Err(format!("{status}: {}", stderr.trim())),
        (_, Err(error)) => Err(error.to_string()),
    };
    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
    state.running = None;
    let ended = crate::clock::now_millis();
    if let Ok(report) = &outcome {
        state.keep(ended, report);
    }
    state.last = Some((ended, outcome));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_power_is_read_from_what_each_system_says() {
        assert_eq!(
            mac_source(
                "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t80%; discharging"
            ),
            Some("battery")
        );
        assert_eq!(mac_source("Now drawing from 'AC Power'\n"), Some("ac"));
        assert_eq!(mac_source("nothing"), None);
        assert_eq!(
            mac_low_power(
                "System-wide power settings:\nCurrently in use:\n lowpowermode         1\n sleep 1\n"
            ),
            Some(true)
        );
        assert_eq!(
            mac_low_power("Currently in use:\n lowpowermode         0\n"),
            Some(false)
        );
        assert_eq!(
            mac_low_power("Currently in use:\n powermode            1\n"),
            Some(true)
        );
        assert_eq!(
            mac_low_power("Currently in use:\n powermode            2\n"),
            Some(false)
        );
        assert_eq!(mac_low_power("Currently in use:\n sleep 1\n"), None);
        assert_eq!(windows_power(0, 1), (Some("battery"), Some(true)));
        assert_eq!(windows_power(1, 0), (Some("ac"), Some(false)));
        assert_eq!(windows_power(255, 0), (None, Some(false)));
        let s = |t: &str, o: &str, st: &str| (t.to_owned(), o.to_owned(), st.to_owned());
        assert_eq!(
            linux_source(&[s("Mains", "1", ""), s("Battery", "", "Charging")]),
            Some("ac")
        );
        assert_eq!(
            linux_source(&[s("Mains", "0", ""), s("Battery", "", "Discharging")]),
            Some("battery")
        );
        assert_eq!(linux_source(&[]), None);
        let power = power();
        assert!(power.get("source").is_some() && power.get("low_power").is_some());
    }

    #[test]
    fn the_end_of_a_long_standard_error_is_kept_within_its_bytes() {
        let long: Vec<u8> = (0..100_000u32).map(|n| b'a' + (n % 26) as u8).collect();
        let kept = end_of(&long[..]);
        assert_eq!(kept.len(), STDERR_KEPT_BYTES);
        assert_eq!(kept.as_bytes(), &long[long.len() - STDERR_KEPT_BYTES..]);
        assert_eq!(end_of(&b"short"[..]), "short");
    }

    /// A child that writes far more to its standard error than a pipe holds (1 MB; a pipe
    /// holds 64 KB) between the lines of its standard output, as fx-tick-1 does with its log
    /// lines: it is followed to its end, its steps and report are taken, and of a failed one
    /// the end of the standard error is the reason.
    #[cfg(unix)]
    #[test]
    fn a_child_that_writes_much_to_its_standard_error_is_followed_to_its_end() {
        let child = |script: &str| {
            std::process::Command::new("sh")
                .args(["-c", script])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        const NOISE: &str = "i=0; while [ $i -lt 1000 ]; do head -c 1024 /dev/zero | tr '\\0' x >&2; i=$((i+1)); done";
        let shared = Mutex::new(RunState {
            running: Some((BENCHES[1], 3, 0, Value::Null)),
            ..RunState::default()
        });
        follow(
            child(&format!(
                "echo '{{\"step\":\"run\",\"n\":1}}'; {NOISE}; echo '{{\"bench\":\"fx-tick-1\",\"median_ms\":1.5}}'"
            )),
            &shared,
        );
        let state = shared.lock().unwrap();
        assert!(state.running.is_none());
        let report = state.last.as_ref().unwrap().1.as_ref().unwrap();
        assert_eq!(report["bench"], "fx-tick-1");
        assert_eq!(state.kept.len(), 1);
        assert_eq!(state.kept[0].1["median_ms"], 1.5);
        drop(state);

        follow(
            child(&format!("{NOISE}; echo the reason >&2; exit 3")),
            &shared,
        );
        let state = shared.lock().unwrap();
        let error = state.last.as_ref().unwrap().1.as_ref().unwrap_err();
        assert!(error.ends_with("the reason"), "{error}");
        assert!(error.len() < STDERR_KEPT_BYTES + 64);
    }
    /// The check of an answer (旧Issue 1993, stage A): the digest of an official run is set beside the one pinned
    /// with the version; a run that is not official (other years, sizes of its own) is not checked.
    #[test]
    fn a_digest_is_set_beside_the_one_pinned_and_a_run_that_only_measures_is_not_checked() {
        for (name, pinned) in REFERENCES {
            let same = answer_check(name, true, &json!(pinned));
            assert_eq!(same["status"], "match");
            assert_eq!(same["stage"], "A");
            assert_eq!(same["reference"], "pinned-digest");
            assert_eq!(same["reference_digest"], pinned);
            assert_eq!(
                same["reference_id"],
                format!("{name}/pinned-{REFERENCE_GENERATION}")
            );
            assert!(same["not_checked_reason"].is_null());
            let other = answer_check(name, true, &json!("0000000000000000"));
            assert_eq!(other["status"], "mismatch");
            let measure_only = answer_check(name, false, &json!(pinned));
            assert_eq!(measure_only["status"], "not_checked");
            assert!(measure_only["reference_digest"].is_null());
            assert_eq!(
                answer_check(name, true, &Value::Null)["status"],
                "not_checked"
            );
        }
        assert_eq!(
            answer_check("fx-sma-2", true, &json!("a"))["status"],
            "not_checked"
        );
        // Every bench that is offered has a digest pinned.
        for name in BENCHES {
            assert!(REFERENCES.iter().any(|(bench, _)| *bench == name), "{name}");
        }
    }

    /// The peak memory of a run (旧Issue 1994): told when the run went past the peak the process had
    /// before it, with the reason when it is not told.
    #[test]
    fn the_peak_memory_is_told_only_when_the_run_went_past_what_the_process_had_held() {
        let io = |kind| std::io::Error::from(kind);
        let got = peak_memory(Ok(30_000_000), Ok(123_456_789));
        assert_eq!(got["peak_memory_mb"], 123.5);
        assert!(got["peak_memory_not_measured"].is_null());
        assert!(got["peak_memory_metric"].as_str().is_some());
        let held_before = peak_memory(Ok(200_000_000), Ok(200_000_000));
        assert!(held_before["peak_memory_mb"].is_null());
        assert!(
            held_before["peak_memory_not_measured"]
                .as_str()
                .unwrap()
                .contains("before")
        );
        let unknown = peak_memory(
            Err(io(std::io::ErrorKind::Unsupported)),
            Err(io(std::io::ErrorKind::Unsupported)),
        );
        assert!(unknown["peak_memory_mb"].is_null());
        assert!(
            unknown["peak_memory_not_measured"]
                .as_str()
                .unwrap()
                .contains("not measured")
        );
        // Where only the start could not be read, the end is the process's own peak.
        assert_eq!(
            peak_memory(Err(io(std::io::ErrorKind::Unsupported)), Ok(50_000_000))["peak_memory_mb"],
            50.0
        );
        // The line of the text a person reads.
        let mut report = json!({"answer_check": answer_check(bench_fx::NAME, true, &json!("x"))});
        report["peak_memory_mb"] = json!(12.3);
        report["peak_memory_metric"] = json!("peak_rss");
        let text = checks_text(&report);
        assert!(
            text.contains("NOT the digest pinned") && text.contains("peak 12.3 MB"),
            "{text}"
        );
    }
}
