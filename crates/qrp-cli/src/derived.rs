//! The derived store's writer (docs/spec/data.md §4.8, runtime.md): after the daily fetch
//! (the daily compute, [`crate::compute`]) and by the maintenance command
//! `quantsdig build-derived-store`, the stored states of the saved Strategies' and Features'
//! expressions are brought up to the fetched day. Previews only read them.

use std::path::Path;
use std::time::Instant;

use qrp_data::{DataPlane, Date};
use qrp_dsl::Program;
use qrp_dsl::derived::{self, Item, Options, Report};
use qrp_feature::FeatureStore;
use qrp_strategy::{Strategy, StrategyStore};
use serde_json::{Value, json};

use crate::error::{Error, Result};

/// A saved definition's name (`<id>/<version>`) and its checked programs.
type Saved = (String, Vec<Program>);

/// The saved definitions whose states are live (kept whatever their size): every
/// Strategy's latest version, then every Feature's latest version that is not hidden, each
/// newest saved first. A definition that no longer checks is reported and left out.
/// Parameters take their declared values. When Tradings exist, the active Tradings'
/// definitions join this set (docs/spec/data.md §4.8).
fn items(data_root: &Path) -> Result<(Vec<Saved>, Vec<Value>)> {
    let mut strategies = Vec::new();
    let mut refused = Vec::new();
    let library = qrp_feature::Library::load(data_root)
        .map_err(|e| Error::Op(format!("read the saved Features: {e}")))?;
    let store_error = |what: &str| {
        let what = what.to_owned();
        move |error: qrp_data::versions::StoreError| Error::Op(format!("{what}: {error}"))
    };
    let listed = StrategyStore::new(data_root)
        .list()
        .map_err(store_error("read the saved Strategies"))?;
    // A version that cannot be read is reported and left out, as one that no longer checks.
    for s in &listed {
        for u in &s.unreadable {
            refused.push(json!({
                "name": format!("{}/{}", s.strategy_id, u.version), "outcome": u.code,
            }));
        }
    }
    let mut saved: Vec<_> = listed
        .into_iter()
        .filter_map(|s| s.versions.into_iter().last())
        .collect();
    saved.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
    for version in saved {
        // A Strategy of the FX market has no daily series to keep.
        if qrp_strategy::fx_script::is_fx(&version.script) {
            continue;
        }
        let name = format!("{}/{}", version.strategy_id, version.version);
        let compiled = match version.definition() {
            Ok(definition) => definition
                .expand(&library)
                .and_then(|expansion| Strategy::compile(&expansion.definition, &[])),
            Err(found) => {
                refused.push(json!({"name": name, "outcome": found.code}));
                continue;
            }
        };
        match compiled {
            Ok(strategy) => {
                // The series a Preview evaluates (an Exit that reads the held position is
                // computed in the day loop from its market subexpressions).
                let programs: Vec<_> = strategy
                    .columns()
                    .iter()
                    .map(|c| c.program.clone())
                    .collect();
                strategies.push((name, version.saved_at, programs));
            }
            Err(diagnostics) => {
                refused.push(json!({"name": name, "outcome": diagnostics[0].diagnostic.code}))
            }
        }
    }
    let mut features = Vec::new();
    for feature in FeatureStore::new(data_root)
        .list()
        .map_err(store_error("read the saved Features"))?
    {
        let Some(version) = feature.versions.into_iter().rev().find(|v| !v.hidden) else {
            continue;
        };
        let name = format!("{}/{}", version.feature_id, version.version);
        match qrp_feature::compile_saved(&version, &[], &library) {
            Ok(compiled) => features.push((name, version.saved_at, vec![compiled.program])),
            Err(error) => refused.push(json!({"name": name, "outcome": error.code})),
        }
    }
    features.sort_by(|a, b| b.1.cmp(&a.1));
    let items = strategies
        .into_iter()
        .chain(features)
        .map(|(name, _, programs)| (name, programs))
        .collect();
    Ok((items, refused))
}

/// The least free disk under the data root with which the batch writes new states, unless
/// `QRP_DERIVED_MIN_FREE_GB` (decimal gigabytes) says otherwise (docs/spec/data.md §4.8).
const MIN_FREE_GB: u64 = 10;

const GB: u64 = 1_000_000_000;

/// The least free bytes with which new states are written: `QRP_DERIVED_MIN_FREE_GB`, or
/// [`MIN_FREE_GB`].
pub fn min_free_bytes() -> Result<u64> {
    match std::env::var("QRP_DERIVED_MIN_FREE_GB") {
        Err(_) => Ok(MIN_FREE_GB * GB),
        Ok(text) => text
            .trim()
            .parse::<u64>()
            .ok()
            .and_then(|gb| gb.checked_mul(GB))
            .ok_or_else(|| {
                Error::Op(format!(
                    "QRP_DERIVED_MIN_FREE_GB must be a whole number of gigabytes, not `{text}`"
                ))
            }),
    }
}

/// The bytes an unprivileged writer can still use on the file system of `path`.
#[cfg(unix)]
pub fn free_bytes(path: &Path) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let failed = |error: std::io::Error| {
        Error::Op(format!(
            "measure the free disk of {}: {error}",
            path.display()
        ))
    };
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|error| failed(std::io::Error::other(error)))?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c_path` is a NUL-terminated path and `stat` is written by the call.
    if unsafe { libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(failed(std::io::Error::last_os_error()));
    }
    // SAFETY: statvfs returned 0, so it filled `stat`.
    let stat = unsafe { stat.assume_init() };
    // The field types differ by platform (u32 on macOS, u64 on Linux).
    #[allow(clippy::unnecessary_cast)]
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// The bytes the current user can still use on the volume of `path` (`GetDiskFreeSpaceExW`,
/// which counts the user's disk quota).
#[cfg(windows)]
pub fn free_bytes(path: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0u64;
    // SAFETY: a NUL-terminated path and a place for the one count asked for.
    if unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(Error::Op(format!(
            "measure the free disk of {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        )));
    }
    Ok(available)
}

/// The store's size and the disk's room, as `status` and `doctor` show them: one line.
pub fn size_line(data_root: &Path) -> String {
    let root = data_root.join(qrp_data::DERIVED_DIR);
    let size = match derived::size(&root) {
        Ok(size) => format!("{} bytes in {} nodes", size.bytes, size.nodes),
        Err(error) => format!("unreadable ({error})"),
    };
    let room = match (free_bytes(data_root), min_free_bytes()) {
        (Ok(free), Ok(min)) if free < min => format!(
            "; WARNING: {} free under the data root, below {}: the daily batch writes no new states",
            gigabytes(free),
            gigabytes(min)
        ),
        (Ok(free), Ok(min)) => format!(
            "; {} free under the data root (new states are written while at least {})",
            gigabytes(free),
            gigabytes(min)
        ),
        (Err(error), _) | (_, Err(error)) => format!("; {error}"),
    };
    format!("derived store: {size}{room}")
}

/// The names a [`states_line`] lists of the definitions that are behind.
const SHOWN_BEHIND: usize = 5;

/// Where the stored states of the saved definitions stand, as `status` and `doctor` show
/// it: one line, and whether it is one to look into (the daily compute recorded the Data
/// Plane's last day, `computed`, and a definition's states are not of that day).
pub fn states_line(data_root: &Path, computed: Option<Date>) -> (bool, String) {
    let read = || -> Result<derived::Standing> {
        let failed = |error: qrp_data::Error| Error::Op(format!("data plane: {error}"));
        let view = DataPlane::new(data_root).open_view().map_err(failed)?;
        let (items, _) = items(data_root)?;
        let items: Vec<Item<'_>> = items
            .iter()
            .map(|(name, programs)| Item {
                name: name.clone(),
                programs: programs.iter().collect(),
            })
            .collect();
        derived::standing(&view, &items).map_err(|error| Error::Op(error.to_string()))
    };
    let standing = match read() {
        Ok(standing) => standing,
        Err(error) => return (false, format!("derived states: not read ({error})")),
    };
    let Some(last) = standing.last else {
        return (false, "derived states: no daily data".to_owned());
    };
    let behind = standing.behind.len();
    let mut line = format!(
        "derived states: {} of {} saved definitions with states are up to {last}",
        standing.with_states - behind,
        standing.with_states
    );
    if behind > 0 {
        let names: Vec<&str> = standing
            .behind
            .iter()
            .take(SHOWN_BEHIND)
            .map(String::as_str)
            .collect();
        let more = match behind - names.len() {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let why = if computed == Some(last) {
            "the daily compute ran for that day and left them (see `derived` in the Service's log, or run `build-derived-store`)"
        } else {
            "the daily compute has not run for that day"
        };
        line.push_str(&format!(
            "; behind: {}{more}; {why}; their evaluations compute the days before the period again",
            names.join(", ")
        ));
    }
    (behind > 0 && computed == Some(last), line)
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / GB as f64)
}

/// Brings the derived store up to the current view for the saved definitions, removes what
/// none of them has reached for 30 days, and writes no new states while the disk under the
/// data root is below [`min_free_bytes`]. Returns the report as one JSON object.
pub fn update(data_root: &Path) -> Result<Value> {
    let started = Instant::now();
    let plane = DataPlane::new(data_root);
    let failed = |error: qrp_data::Error| Error::Op(format!("data plane: {error}"));
    let mut view = plane.open_view().map_err(failed)?;
    let (items, refused) = items(data_root)?;
    let items: Vec<Item<'_>> = items
        .iter()
        .map(|(name, programs)| Item {
            name: name.clone(),
            programs: programs.iter().collect(),
        })
        .collect();
    let options = Options {
        now: u64::try_from(crate::clock::now_secs()).unwrap_or(0),
        free_bytes: free_bytes(data_root)?,
        min_free_bytes: min_free_bytes()?,
    };
    let report = derived::update(&view, &items, &options)
        .map_err(|error| Error::Op(format!("derived store: {error}")))?;
    drop(items);
    let benchmarks = benchmarks(data_root, &mut view)?;
    let mut out = report_json(&report, &options, refused, view.number(), started);
    out["benchmarks"] = benchmarks;
    Ok(out)
}

/// Brings the benchmarks of QQL's measures (`mkt_return` and the others) up to the view
/// under the saved Settings ([`qrp_qql::benchmark`]): the fetched days only.
fn benchmarks(data_root: &Path, view: &mut qrp_data::View) -> Result<Value> {
    let started = Instant::now();
    let settings = crate::setup::settings(data_root)?.map(|s| qrp_dsl::Settings {
        target_gross_budget_jpy: s.target_gross_budget_jpy,
        minimum_purchasable_lots: s.minimum_purchasable_lots,
    });
    let report = qrp_qql::benchmark::update(view, settings.as_ref())
        .map_err(|error| Error::Op(format!("benchmarks: {error}")))?;
    let parts: Vec<Value> = report
        .parts
        .iter()
        .map(|p| json!({"name": p.name, "outcome": p.outcome, "computed": p.computed}))
        .collect();
    Ok(json!({
        "parts": parts,
        "through": report.through.map(|d| d.to_string()),
        "removed": report.removed,
        "ms": started.elapsed().as_millis() as u64,
    }))
}

fn report_json(
    report: &Report,
    options: &Options,
    refused: Vec<Value>,
    view: u64,
    started: Instant,
) -> Value {
    let items: Vec<Value> = report
        .items
        .iter()
        .map(|item| {
            json!({
                "name": item.name,
                "outcome": item.outcome,
                "nodes": item.nodes,
                "resumed_after": item.resumed_after.map(|d| d.to_string()),
                "valid_through": item.valid_through.map(|d| d.to_string()),
                "ms": item.ms,
            })
        })
        .chain(refused)
        .collect();
    let warning = report.low_disk.then(|| {
        format!(
            "{} free under the data root, below {}: no new states were written",
            gigabytes(options.free_bytes),
            gigabytes(options.min_free_bytes)
        )
    });
    json!({
        "event": "derived",
        "view": view,
        "items": items,
        "bytes": report.size.bytes,
        "nodes": report.size.nodes,
        "free_bytes": options.free_bytes,
        "min_free_bytes": options.min_free_bytes,
        "warning": warning,
        "removed_artifacts": report.removed_nodes,
        "removed_boundaries": report.removed_boundaries,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use qrp_strategy::{Definition, Threshold};
    use serde_json::json;

    use super::*;

    #[test]
    fn the_free_disk_is_measured() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_bytes(dir.path()).unwrap() > 0);
        assert!(free_bytes(&dir.path().join("missing")).is_err());
    }

    /// Twelve weekdays of one instrument from 2024-01-01, published in one view.
    fn publish(root: &Path) {
        let mut days = Vec::new();
        let mut d = qrp_data::Date::parse("2024-01-01").unwrap();
        while days.len() < 30 {
            days.push(d);
            d = d.next();
        }
        let plane = DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        let calendar: Vec<Value> = days
            .iter()
            .map(|d| json!({"Date": d.to_string(), "HolDiv": if (d.0 + 3).rem_euclid(7) < 5 {"1"} else {"0"}}))
            .collect();
        ingest
            .add_calendar(
                json!({ "data": calendar }).to_string().as_bytes(),
                days[0],
                days[days.len() - 1],
            )
            .unwrap();
        let bars: Vec<Value> = days
            .iter()
            .filter(|d| (d.0 + 3).rem_euclid(7) < 5)
            .enumerate()
            .map(|(t, d)| {
                json!({"Date": d.to_string(), "Code": "72030", "O": 100.0 + t as f64,
                       "H": 100.0 + t as f64, "L": 100.0 + t as f64, "C": 100.0 + t as f64,
                       "Vo": 1000.0, "AdjFactor": 1.0})
            })
            .collect();
        ingest
            .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
            .unwrap();
        ingest.publish().unwrap();
    }

    #[test]
    fn stores_the_saved_strategies_and_features_states() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        publish(root);
        StrategyStore::new(root)
            .save(
                None,
                "RSI",
                &qrp_strategy::script::lift(&Definition {
                    chart_reads: Vec::new(),
                    exit_held: None,
                    selection: None,
                    exit_signal: None,
                    exit_threshold: None,
                    declarations: "$Day:2\nimport primary jquants.equity.daily as s".into(),
                    filter: None,
                    entry: "linear_score(rolling_mean(100*wilder_mean(s.close,$Day,start=\"2024-01-01T00:00:00+00:00\"),3),30,70)".into(),
                    exit: "pct_change(s.close,1)<-0.02".into(),
                    exit1: None,
                    entry_threshold: Threshold::Value(0.4),
                    exit1_ratio: None,
                    exit_more_ratios: Vec::new(),
                }),
                "2026-10-21T00:00:00Z",
            )
            .unwrap();
        // Before the batch the definition is behind: a line to look into only once the
        // daily compute has recorded that day.
        let last = Date::parse("2024-01-30").unwrap();
        let (look, line) = states_line(root, None);
        assert!(!look, "{line}");
        assert!(
            line.starts_with(
                "derived states: 0 of 1 saved definitions with states are up to 2024-01-30; behind: "
            ) && line.contains("; the daily compute has not run for that day; "),
            "{line}"
        );
        let (look, line) = states_line(root, Some(last));
        assert!(look, "{line}");
        assert!(
            line.contains("; the daily compute ran for that day and left them "),
            "{line}"
        );
        let first = update(root).unwrap();
        assert_eq!(first["items"][0]["outcome"], "BUILT", "{first}");
        assert_eq!(
            states_line(root, Some(last)),
            (
                false,
                "derived states: 1 of 1 saved definitions with states are up to 2024-01-30"
                    .to_owned()
            )
        );
        // `wilder_mean` only: `rolling_mean` and `pct_change` read their windows again.
        assert_eq!(first["items"][0]["nodes"], 1, "{first}");
        assert_eq!(first["benchmarks"]["parts"][0]["name"], "market", "{first}");
        assert_eq!(
            first["benchmarks"]["parts"][0]["outcome"], "BUILT",
            "{first}"
        );
        let again = update(root).unwrap();
        assert_eq!(again["items"][0]["outcome"], "UP_TO_DATE", "{again}");
        assert_eq!(
            again["benchmarks"]["parts"][0]["outcome"], "UP_TO_DATE",
            "{again}"
        );
        assert!(again["bytes"].as_u64().unwrap() > 0);
        assert_eq!(again["nodes"], 1, "{again}");
        assert!(root.join("derived/nodes").is_dir());
    }
}
