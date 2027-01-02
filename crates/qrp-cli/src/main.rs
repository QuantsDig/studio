//! `qrp`: the operations CLI (docs/spec/runtime.md §1).
//!
//! The operations are `install <dist-dir>`, `update <dist-dir>`, `rollback`, `start`, `stop`,
//! `status` and `doctor`. `quantsdig mcp` serves the same operations as MCP tools over stdio
//! (`mcp.rs`), with the Strategy exploration tools that use the Service's HTTP API
//! (`explore.rs`); it is another entrance, not an operation. `qrp __service <home> <port>` is
//! internal: `start` runs the current release's binary with it to become the Service. It is not
//! an operation. `quantsdig relayout-data-plane` is maintenance of the Data Plane's storage
//! (`relayout_data_plane`), `quantsdig upgrade-data-plane` of its format (`upgrade_data_plane`)
//! and `quantsdig build-derived-store` of the derived store
//! (`build_derived_store`); they are not operations either and are not MCP tools.

mod accounts;
// Only tests that need a process of their own use it (`open_files`, `home`, `secret_file`).
#[cfg(test)]
mod alone;
mod api;
mod autostart;
mod bench;
mod bench_accel;
mod bench_fx;
mod bench_send;
mod bench_tick;
mod brand;
mod calendar_check;
mod chart_png;
mod clock;
mod compute;
mod consent;
mod crypto_push;
mod crypto_ticks;
mod crypto_view;
mod crypto_watch;
mod daily;
mod data_check;
mod data_keys;
mod data_series;
mod delisting;
mod demo;
mod demo_synth;
mod derived;
mod earlier_homes;
mod earnings_calendar;
mod error;
mod exact_json;
mod explore;
mod features;
mod fetch;
mod fx_daily;
mod fx_follow;
mod fx_live;
mod fx_orders;
mod fx_slippage;
mod fx_swaps;
mod fx_synthetic;
mod fx_ticks;
mod fx_view;
mod fx_watch;
mod handbook;
mod home;
mod http;
mod lan;
mod live_report;
mod lot_sizes;
mod mcp;
mod mcp_handbook;
mod mcp_skills;
#[cfg(test)]
mod mock;
mod notify;
mod open_files;
mod operation_cli;
mod operations;
mod parts;
mod places;
mod practices;
mod private;
mod proposals;
mod provider_cli;
mod provider_data;
mod provider_data_follow;
mod provider_history;
mod provider_hub;
mod provider_install;
mod public_demo;
#[cfg(test)]
#[path = "../tests/python_tools/mod.rs"]
mod python_tools;
mod qql;
mod qql_reference;
mod qql_sweep;
mod queue;
mod remote;
mod report;
mod rules;
mod run_setup;
mod secret_file;
mod service;
mod setup;
mod shut;
mod strategies;
mod tick_bars;
mod tick_capture;
mod tradings;
mod updates;
mod worker;

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use error::{Context, Error, Result};
use home::{CURRENT, Dist, Home, PREVIOUS};
use queue::Queue;

const USAGE: &str = "usage: quantsdig <install <dist-dir> | update <dist-dir> | rollback | start | stop | status | doctor | mcp [--read-only | --with-install]> (`quantsdig help` says what each does; `quantsdig version` says which build this is)";

/// The arguments that print what each operation does. Not an operation.
const HELP_ARGS: [&str; 3] = ["help", "--help", "-h"];

/// The arguments that print which build this is (`version()`). Not an operation.
const VERSION_ARGS: [&str; 3] = ["version", "--version", "-V"];

/// Maintenance: lays the Data Plane out by calendar month (`relayout_data_plane`). Not an
/// operation and not an MCP tool.
const RELAYOUT_ARG: &str = "relayout-data-plane";

/// Maintenance: seals the Data Plane's paid relations, or makes them plain again
/// (`seal_data_plane`). Not an operation and not an MCP tool.
const SEAL_ARG: &str = "seal-data-plane";

/// Maintenance: copies the series files beside the Data Plane into declared relations of
/// it, or has the files read again (`move_series`). Not an operation and not an MCP tool.
const MOVE_SERIES_ARG: &str = "move-series";
const MOVE_SERIES_DESCRIPTION: &str = "Add the rows of <data root>/series/ (policy rates, ECB reference rates, CFTC reports and the days they came out on) that the Data Plane's declared relations do not hold, and have the views read the relations while they tell what the files tell (docs/spec/data.md 4.24). --dry-run only counts; --back has the files read again (nothing is removed). No value is printed.";
/// Maintenance: compares the ledger of tries with the query history, or writes it again from
/// the history (`qql::tried_ledger`). Not an operation and not an MCP tool.
const QQL_TRIED_ARG: &str = "qql-tried";

/// Maintenance: upgrades the Data Plane of the previous format in place of fetching it
/// again (`upgrade_data_plane`). Not an operation and not an MCP tool.
const UPGRADE_ARG: &str = "upgrade-data-plane";
const REFETCH_FINS_ARG: &str = "refetch-fins";
const SERVE_DEMO_ARG: &str = "serve-demo";
/// Maintenance: asks what the Standard plan adds for the days already fetched
/// (`fetch::fetch_standard`). Not an operation and not an MCP tool.
const FETCH_STANDARD_ARG: &str = "fetch-standard";

/// Maintenance: brings the derived store up to date (`build_derived_store`). Not an
/// operation and not an MCP tool.
const BUILD_DERIVED_ARG: &str = "build-derived-store";

/// Maintenance: adds the decisions of the past years to a Data Plane filled from the current
/// 指定履歴 only (`delisting::backfill_history`). Not an operation and not an MCP tool.
const BACKFILL_DELISTING_ARG: &str = "backfill-delisting-history";

/// Maintenance: adds the 監理銘柄 events of the past years (`delisting::backfill_supervision`).
/// Not an operation and not an MCP tool.
const BACKFILL_SUPERVISION_ARG: &str = "backfill-supervision-history";

/// Maintenance: adds central banks' policy rates from a CSV file to the file beside the Data
/// Plane (`import_policy_rates`). Not an operation and not an MCP tool.
const IMPORT_POLICY_RATES_ARG: &str = "import-policy-rates";
/// Maintenance: adds the ECB's euro reference rates from a CSV file to the file beside the
/// Data Plane (`import_fx_reference`). Not an operation and not an MCP tool.
const IMPORT_FX_REF_ARG: &str = "import-fx-ref";
const IMPORT_FX_REF_DESCRIPTION: &str = "Add the ECB's euro foreign exchange reference rates of a CSV file to <data root>/series/fx_ref_ecb.csv (docs/spec/data.md §4.20): the long daily history of the currencies (1999 on, one value a day; a pair is the ratio of two of them). Reads the ECB's eurofxref-hist.csv (from https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist.zip) or its daily eurofxref.csv; nothing is fetched. Rows are only added: a date already told with the same values adds nothing, one told differently adds a row known later. New rows are read from the day after the import; with --history (the first fill of the past) from the day after each row's own date. The Data Plane is not touched and its format stays; removing the file removes the rates. Source: ECB. Safe while the Service runs.";
/// Maintenance: adds the trading units of instruments from a CSV file to the Data Plane
/// (`import_lot_sizes`). Not an operation and not an MCP tool.
const IMPORT_LOT_SIZES_ARG: &str = "import-lot-sizes";
const IMPORT_LOT_SIZES_DESCRIPTION: &str = "Add the trading unit (shares per lot) of instruments that do not trade in lots of 100 (ETFs and the like) from a CSV file to the Data Plane's relation jpx.lot_size.v1 (docs/spec/data.md 4.25). The file's first line is `code,from,shares`: a 4-character code, the day the unit holds from (YYYY-MM-DD) and the shares per lot; an empty `shares` takes the code back to 100 from that day. Nothing is fetched: the person writes the file from the exchange's or the broker's listing. Rows are only added; a code and day told again with another value is a new row that is read from then on, and the same value adds nothing. A Preview, an operation and the budget rule of the population count such an instrument in its unit (the unit in force on the run's last session, for the whole run); an instrument without a row stays at 100, so a Data Plane without rows gives the results it gave. `--list` prints what is kept. Safe while the Service runs.";
/// Maintenance: adds the CFTC's Commitments of Traders of the currency futures from a CSV
/// file to the file beside the Data Plane (`import_cot`). Not an operation and not an MCP
/// tool.
const IMPORT_COT_ARG: &str = "import-cot";
const IMPORT_COT_DESCRIPTION: &str = "Add the CFTC's Commitments of Traders of the currency futures of a CSV file to <data root>/series/cot.csv (docs/spec/data.md §4.21): per report date (a Tuesday as a rule) and market (EUR, JPY, GBP, AUD, CAD, CHF, NZD, MXN and the dollar index DXY) the open interest and the contracts held long and short by noncommercial and commercial traders (Legacy report, 1986 on) and by dealers, asset managers and leveraged funds (Traders in Financial Futures report, 2006 on), futures only. Reads a yearly text file of either report from https://www.cftc.gov/MarketReports/CommitmentsofTraders/HistoricalCompressed/index.htm (unzipped) or the CSV of either from publicreporting.cftc.gov; nothing is fetched, the rows of other markets are left, and the two reports of a date fill one row. Rows are only added: a report already told with the same values adds nothing, one told differently adds a row known later. A report is read from the day after the day it came out on, as recorded in <data root>/series/cot_released.csv (import-cot-released), and a report of a date with no such record is not read at all. Without --history the reports this import adds of a date with no record are recorded as first seen today (read from tomorrow); with --history (the fill of the past) nothing is recorded, so those reports wait for their record. The Data Plane is not touched and its format stays; removing the file removes the reports. Source: CFTC. Safe while the Service runs.";
/// Maintenance: adds the days the CFTC's reports came out on from a CSV file to the file
/// beside the reports (`import_cot_released`). Not an operation and not an MCP tool.
const IMPORT_COT_RELEASED_ARG: &str = "import-cot-released";
const IMPORT_COT_RELEASED_DESCRIPTION: &str = "Add the days the CFTC's Commitments of Traders came out on, of a CSV file `date,released,source` (the report's date, the day it came out on in U.S. Eastern time, and where that is recorded: a link to the CFTC's release schedule or press release), to <data root>/series/cot_released.csv (docs/spec/data.md §4.21). The reports of series/cot.csv are read from the day after `released`, and a report of a date with no record is not read. Rows are only added: a date already recorded with the same day adds nothing, and one recorded with another day is refused (a person corrects the file's row). Nothing is fetched. Safe while the Service runs.";
const IMPORT_POLICY_RATES_DESCRIPTION: &str = "Add the central banks' policy rates of a CSV file to <data root>/series/policy_rate.csv (docs/spec/data.md §4.16), which the FX expressions read as `m.base_rate` and `m.quote_rate`. The file is BIS's CSV of WS_CBPOL (columns REF_AREA, TIME_PERIOD, OBS_VALUE; the daily rows of US, JP, XM, GB, AU, NZ, CA, CH are read) or `date,currency,percent[,known]`. Rows are only added: a row is kept with the first day it may be read (`known`), and a reading of a past day never changes. Without `--history` a new row is known from the day after the import (UTC), so a rate is never read before this machine had it; with `--history` (the first import of the past years) each row is known from the day after its own date. A rate the file already tells is skipped, so the same CSV can be imported again. The Data Plane is not touched (no relation, no format change); deleting the file removes the rates. Nothing is fetched. Safe while the Service runs. Source to cite when shown: BIS, Central bank policy rates (WS_CBPOL).";

/// Maintenance: reads GMO's swaps into the file beside the Data Plane (`fx_swaps::run`).
/// Not an operation and not an MCP tool.
const FETCH_FX_SWAPS_ARG: &str = fx_swaps::ARG;
const FETCH_FX_SWAPS_DESCRIPTION: &str = fx_swaps::DESCRIPTION;

/// Maintenance: writes the price-side relations out as NDJSON for the external cross-check
/// (`export_lake`). Not an operation and not an MCP tool.
const EXPORT_LAKE_ARG: &str = "export-lake";

/// Maintenance (read only): the rule calendar of `earnings_in_sessions` against the Data
/// Plane's calendar (`calendar_check::run`). Not an operation and not an MCP tool.
const CALENDAR_CHECK_ARG: &str = "calendar-check";
const CALENDAR_CHECK_DESCRIPTION: &str = "Compare the exchange's rule calendar (weekends, national holidays, the year-end closure; docs/spec/time.md §6, what `earnings_in_sessions` counts with) with the calendar the Data Plane holds, day by day, and list the days they differ on (a trading day on one and closed on the other) with the Lake's `HolDiv`. `--limit <n>` shows at most n days (50 by default). A day listed is where `earnings_in_sessions` may be off by one around it. Only reads.";

/// Maintenance: the engine's side of the external cross-check (`cross_check_emit`,
/// `cross_check_diff`). Not operations and not MCP tools.
const CROSS_CHECK_EMIT_ARG: &str = "cross-check-emit";
const CROSS_CHECK_DIFF_ARG: &str = "cross-check-diff";

/// Maintenance: converts the saved Strategy versions written role by role into scripts
/// (`upgrade_strategies`). Not an operation and not an MCP tool.
const UPGRADE_STRATEGIES_ARG: &str = "upgrade-strategies";

/// Maintenance: takes `minimum_purchasable_lots` out of the saved Strategy versions
/// (`strip_strategy_lots`). Not an operation and not an MCP tool.
const STRIP_STRATEGY_LOTS_ARG: &str = "strip-strategy-lots";

/// Maintenance: takes `max_positions` and `max_position_ratio` out of the saved Strategy
/// versions (`strip_strategy_slots`). Not an operation and not an MCP tool.
const STRIP_STRATEGY_SLOTS_ARG: &str = "strip-strategy-slots";

/// Maintenance: gives each operation and Paper Trading the holding limit of the Strategy
/// versions it ran (`copy_slots_to_runs`). Run it before `strip-strategy-slots`. Not an
/// operation and not an MCP tool.
const COPY_SLOTS_TO_RUNS_ARG: &str = "copy-slots-to-runs";

/// Maintenance: writes again the saved Strategy versions whose `exit(…)` reads the position,
/// the terms that read it as `exit_held(…)` (`split_strategy_exits`). Not an operation and not
/// an MCP tool.
const SPLIT_STRATEGY_EXITS_ARG: &str = "split-strategy-exits";
const UNIVERSE_STRATEGY_CLAUSES_ARG: &str = "universe-strategy-clauses";

/// Maintenance: the Service starts at login (`autostart::run`). Not an operation and not an
/// MCP tool.
const AUTOSTART_ARG: &str = "autostart";

/// Measurement: the currency benchmark over synthetic bars of its own (`bench::run`). Not an
/// operation and not an MCP tool; it needs no home.
const BENCH_ARG: &str = "bench";
const BENCH_DESCRIPTION: &str = "Measure this machine: make synthetic 1-minute bars of one currency pair (3 years, some 1.13 million bars: the period is fixed, so every result is of the same bars) in a temporary directory, run a moving-average cross over them several times (some 2 seconds of runs, 3 to 20) through the trial the screens use, print the best time, the bars a second and the time over the memory floor, and remove the directory. Needs no home, no data and no contract; reads nothing of a home and sends nothing. The bars are invented and say nothing about a market. `--json` prints the result as one JSON object. Uses about 300 MB of memory and 100 MB of disk while it runs.";

/// Maintenance: the providers of the running Service (`provider_cli::run`). Not an operation and
/// not an MCP tool.
const PROVIDER_ARG: &str = "provider";

/// Maintenance: the operations of the running Service and whether each follows its Strategy's
/// latest version (`operation_cli::run`). Not an MCP tool.
const OPERATION_ARG: &str = "operation";

/// Maintenance: prints what the handbook takes from the code (`handbook::run`). Not an
/// operation and not an MCP tool.
const HANDBOOK_DATA_ARG: &str = "handbook-data";

/// An operation: its name, whether it takes the dist directory, whether it only reads, and
/// what it does. `quantsdig help` and the MCP tool list both describe the operations from this.
pub struct Operation {
    pub name: &'static str,
    pub takes_dist: bool,
    pub read_only: bool,
    pub description: &'static str,
}

pub const OPERATIONS: [Operation; 7] = [
    Operation {
        name: "install",
        takes_dist: true,
        read_only: false,
        description: "Install a dist (a directory with the quantsdig binary, BUILD_ID and web/) into QUANTSDIG_HOME and create the data root. Fails when a build is already installed; use update.",
    },
    Operation {
        name: "update",
        takes_dist: true,
        read_only: false,
        description: "Make a new dist current and keep the replaced build as the one previous build for rollback. A running Service is restarted on the same port; a fetch task it was running becomes FAILED (INTERRUPTED).",
    },
    Operation {
        name: "rollback",
        takes_dist: false,
        read_only: false,
        description: "Make the previous build current and restart a running Service. There is only one previous build, so a second rollback fails.",
    },
    Operation {
        name: "start",
        takes_dist: false,
        read_only: false,
        description: "Start the Service (screens, HTTP API, Worker) on 127.0.0.1, port QUANTSDIG_PORT (default 8000), and print its URL. Fails when it is already running.",
    },
    Operation {
        name: "stop",
        takes_dist: false,
        read_only: false,
        description: "Stop the Service. A fetch task it was running becomes FAILED (INTERRUPTED); resume it on the data settings screen (/setup). Succeeds when the Service is not running, and then names the home it looked in (QUANTSDIG_HOME, else `.qrp-rs` in the user folder): the Windows desktop app's home is another one (step 6 of the provider guide), and its Service is stopped from its tray menu (終了).",
    },
    Operation {
        name: "status",
        takes_dist: false,
        read_only: true,
        description: "Show the current and previous build, the Service state and URL, the public origin when ~/.qrp-rs/public-origin exists, the last completed fetch of each source (J-Quants, 日本銀行 USD/JPY), whether the daily fetch is on and when it next runs, the daily compute's hour and last run, the Queue counts, the failed fetch tasks not yet resumed, and the derived store's size with the free disk under the data root. Only reads.",
    },
    Operation {
        name: "doctor",
        takes_dist: false,
        read_only: true,
        description: "Check that the Service runs, runs the installed build and reads the Data Plane: one ok / FAIL line per check, and a failure when any check fails; then an info line with the derived store's size and the free disk under the data root (a warning, not a check, when it is below the batch's threshold). Only reads.",
    },
];

/// The Service port when `QUANTSDIG_PORT` is not set.
const DEFAULT_PORT: u16 = 8000;

/// Writes one line of an operation's output.
macro_rules! say {
    ($out:expr, $($arg:tt)*) => {
        writeln!($out, $($arg)*).context(|| "write the output".to_owned())?
    };
}

fn main() -> ExitCode {
    // Before anything is opened: a view of a sealed Data Plane holds a file per segment.
    open_files::raise();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The bundled synthetic provider (`quantsdig __provider synth-fx …`): it opens no home and no
    // Data Plane, and speaks Provider Spec on stdin/stdout (crates/qrp-synth-fx).
    if let [first, name, rest @ ..] = &args[..]
        && first == qrp_synth_fx::PROVIDER_ARG
        && name == qrp_synth_fx::COMMAND_NAME
    {
        return ExitCode::from(qrp_synth_fx::run(rest).clamp(0, 255) as u8);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // The keys of sealed Data Planes are kept for the home this process works in.
    match args[..] {
        [service::SERVICE_ARG, home, _] => data_keys::install(Path::new(home)),
        _ => {
            if let Ok(home) = Home::resolve() {
                data_keys::install(home.root());
                // What a handed-out build keeps shut is shut for this process's compile too (the
                // nightly computation of the derived states is a command, not the Service).
                let _ = shut::Shut::of_this_build_at(&home.open_features_file());
            }
        }
    }
    match args[..] {
        [service::SERVICE_ARG, home, port] => return service::run(Path::new(home), port),
        [SERVE_DEMO_ARG] => {
            return match service_port()
                .and_then(|port| Home::resolve().and_then(|home| service::serve_demo(&home, port)))
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("quantsdig: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        [mcp::MCP_ARG] => return mcp::run(false, false),
        [mcp::MCP_ARG, mcp::READ_ONLY_ARG] => return mcp::run(true, false),
        [mcp::MCP_ARG, mcp::WITH_INSTALL_ARG] => return mcp::run(false, true),
        // `quantsdig mcp --help` is a question about the command, not a request to serve MCP: answer it with
        // the help (which says how `mcp` is registered), as `quantsdig help` does.
        [mcp::MCP_ARG, arg] if HELP_ARGS.contains(&arg) => {
            let _ = std::io::stdout().write_all(help().as_bytes());
            return ExitCode::SUCCESS;
        }
        [arg] if HELP_ARGS.contains(&arg) => {
            // A closed stdout (`quantsdig help | head`) is not an error to report.
            let _ = std::io::stdout().write_all(help().as_bytes());
            return ExitCode::SUCCESS;
        }
        [arg] if VERSION_ARGS.contains(&arg) => {
            let _ = std::io::stdout().write_all(version().as_bytes());
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let result = match args[..] {
        [RELAYOUT_ARG] => relayout_data_plane(&mut std::io::stdout()),
        [UPGRADE_ARG] => upgrade_data_plane(&mut std::io::stdout()),
        [REFETCH_FINS_ARG] => refetch_fins(&mut std::io::stdout()),
        [FETCH_STANDARD_ARG, ref rest @ ..] => fetch_standard(rest, &mut std::io::stdout()),
        [SEAL_ARG, ref rest @ ..] => seal_data_plane(rest, &mut std::io::stdout()),
        [BENCH_ARG, ref rest @ ..] => bench::run(rest, build_id(), &mut std::io::stdout()),
        [MOVE_SERIES_ARG, ref rest @ ..] => move_series(rest, &mut std::io::stdout()),
        [QQL_TRIED_ARG, ref rest @ ..] => qql_tried(rest, &mut std::io::stdout()),
        [BUILD_DERIVED_ARG] => build_derived_store(&mut std::io::stdout()),
        [BACKFILL_DELISTING_ARG] => backfill_delisting_history(&mut std::io::stdout()),
        [BACKFILL_SUPERVISION_ARG] => backfill_supervision_history(&mut std::io::stdout()),
        [IMPORT_FX_REF_ARG, ref rest @ ..] => {
            let out = &mut std::io::stdout();
            import_fx_reference(rest, out).and_then(|()| follow_moved_series(out))
        }
        [IMPORT_COT_ARG, ref rest @ ..] => {
            let out = &mut std::io::stdout();
            import_cot(rest, out).and_then(|()| follow_moved_series(out))
        }
        [IMPORT_COT_RELEASED_ARG, file] => {
            let out = &mut std::io::stdout();
            import_cot_released(file, out).and_then(|()| follow_moved_series(out))
        }
        [IMPORT_LOT_SIZES_ARG, ref rest @ ..] => import_lot_sizes(rest, &mut std::io::stdout()),
        [IMPORT_POLICY_RATES_ARG, ref rest @ ..] => {
            let out = &mut std::io::stdout();
            import_policy_rates(rest, out).and_then(|()| follow_moved_series(out))
        }
        [FETCH_FX_SWAPS_ARG, ref rest @ ..] => fx_swaps::run(rest, &mut std::io::stdout()),
        [EXPORT_LAKE_ARG, ref rest @ ..] => export_lake(rest, &mut std::io::stdout()),
        [CALENDAR_CHECK_ARG, ref rest @ ..] => calendar_check::run(rest, &mut std::io::stdout()),
        [CROSS_CHECK_EMIT_ARG, ref rest @ ..] => cross_check_emit(rest, &mut std::io::stdout()),
        [CROSS_CHECK_DIFF_ARG, ref rest @ ..] => cross_check_diff(rest, &mut std::io::stdout()),
        [UPGRADE_STRATEGIES_ARG] => upgrade_strategies(true, &mut std::io::stdout()),
        [UPGRADE_STRATEGIES_ARG, "--check"] => upgrade_strategies(false, &mut std::io::stdout()),
        [HANDBOOK_DATA_ARG] => handbook::run(&mut std::io::stdout()),
        [AUTOSTART_ARG, ref rest @ ..] => {
            Home::resolve().and_then(|home| autostart::run(rest, &home, &mut std::io::stdout()))
        }
        [PROVIDER_ARG, ref rest @ ..] => provider_cli::run(rest, &mut std::io::stdout()),
        [OPERATION_ARG, ref rest @ ..] => operation_cli::run(rest, &mut std::io::stdout()),
        [STRIP_STRATEGY_LOTS_ARG] => strip_strategy_lots(true, &mut std::io::stdout()),
        [STRIP_STRATEGY_LOTS_ARG, "--check"] => strip_strategy_lots(false, &mut std::io::stdout()),
        [STRIP_STRATEGY_SLOTS_ARG] => strip_strategy_slots(true, &mut std::io::stdout()),
        [STRIP_STRATEGY_SLOTS_ARG, "--check"] => {
            strip_strategy_slots(false, &mut std::io::stdout())
        }
        [COPY_SLOTS_TO_RUNS_ARG] => copy_slots_to_runs(true, &mut std::io::stdout()),
        [COPY_SLOTS_TO_RUNS_ARG, "--check"] => copy_slots_to_runs(false, &mut std::io::stdout()),
        [SPLIT_STRATEGY_EXITS_ARG] => split_strategy_exits(true, &mut std::io::stdout()),
        [SPLIT_STRATEGY_EXITS_ARG, "--check"] => {
            split_strategy_exits(false, &mut std::io::stdout())
        }
        [UNIVERSE_STRATEGY_CLAUSES_ARG] => universe_strategy_clauses(true, &mut std::io::stdout()),
        [UNIVERSE_STRATEGY_CLAUSES_ARG, "--check"] => {
            universe_strategy_clauses(false, &mut std::io::stdout())
        }
        _ => operate(&args, &mut std::io::stdout()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        // The reader closed stdout (`quantsdig status | head`): it has read what it wanted, so the
        // CLI ends quietly instead of reporting a broken pipe.
        Err(Error::Io(_, error)) if error.kind() == std::io::ErrorKind::BrokenPipe => {
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("quantsdig: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs one operation given as CLI arguments, writing its output to `out`. The CLI and the MCP
/// tools both run operations through this.
fn operate(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    match args[..] {
        ["install", dist] => install(&home, Path::new(dist), out),
        ["update", dist] => update(&home, Path::new(dist), out),
        ["rollback"] => rollback(&home, out),
        ["start"] => start(&home, out),
        ["stop"] => stop(&home, out),
        ["status"] => status(&home, out),
        ["doctor"] => doctor(&home, out),
        _ => Err(Error::Op(USAGE.into())),
    }
}

/// The build of the dist this binary runs from (the `BUILD_ID` beside it), if it runs from one.
fn build_id() -> Option<String> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| std::fs::read_to_string(exe.with_file_name(home::BUILD_ID)).ok())
        .map(|text| text.trim().to_owned())
        .filter(|id| !id.is_empty())
}

/// What `quantsdig version` prints: the product's name and the build of the dist this binary
/// runs from (the `BUILD_ID` beside it). A binary outside a dist (a development build) says so.
fn version() -> String {
    match build_id() {
        Some(id) => format!("{} (quantsdig) build {id}\n", brand::NAME),
        None => format!(
            "{} (quantsdig): no BUILD_ID beside this binary, so this is not a dist build\n",
            brand::NAME
        ),
    }
}

/// What `quantsdig help` prints: the way in (install, start, status), then the usage and one
/// paragraph per operation.
fn help() -> String {
    let mut text = String::from(
        "usage: quantsdig <operation>\n\n\
         getting started (the desktop app does the first two for you):\n  \
         quantsdig install <dist-dir>   place a dist in the home (QUANTSDIG_HOME) and create the data root\n  \
         quantsdig start                start the Service and print its URL; open the URL in a browser\n  \
         quantsdig status               show the build, the Service and the data; `quantsdig doctor` checks them\n  \
         quantsdig stop                 stop the Service\n  \
         quantsdig version              print which build this is\n\
         What each does, and what else there is, follows.\n\n\
         operations (also served as MCP tools by `quantsdig mcp`):\n",
    );
    for op in &OPERATIONS {
        let name = if op.takes_dist {
            format!("{} <dist-dir>", op.name)
        } else {
            op.name.to_owned()
        };
        text.push_str(&format!("  {name}\n      {}\n", op.description));
    }
    let provider_synopsis = provider_cli::SYNOPSIS;
    text.push_str(&format!(
        "\nmaintenance (not MCP tools):\n  {RELAYOUT_ARG}\n      {RELAYOUT_DESCRIPTION}\n  {UPGRADE_ARG}\n      {UPGRADE_DESCRIPTION}\n  {REFETCH_FINS_ARG}\n      {REFETCH_FINS_DESCRIPTION}\n  {SERVE_DEMO_ARG}\n      {SERVE_DEMO_DESCRIPTION}\n  {FETCH_STANDARD_ARG} [--from <date>] [--to <date>]\n      {FETCH_STANDARD_DESCRIPTION}\n  {SEAL_ARG} <on | off | status>\n      {SEAL_DESCRIPTION}\n  {BENCH_ARG} [--json] [--progress]\n      {BENCH_DESCRIPTION}\n  {MOVE_SERIES_ARG} [--dry-run | --back]\n      {MOVE_SERIES_DESCRIPTION}\n  {QQL_TRIED_ARG} <check | rebuild>\n      {QQL_TRIED_DESCRIPTION}\n  {BUILD_DERIVED_ARG}\n      {BUILD_DERIVED_DESCRIPTION}\n  {BACKFILL_DELISTING_ARG}\n      {BACKFILL_DELISTING_DESCRIPTION}\n  {BACKFILL_SUPERVISION_ARG}\n      {BACKFILL_SUPERVISION_DESCRIPTION}\n  {IMPORT_POLICY_RATES_ARG} <file.csv> [--history]\n      {IMPORT_POLICY_RATES_DESCRIPTION}\n  {IMPORT_FX_REF_ARG} <file.csv> [--history]\n      {IMPORT_FX_REF_DESCRIPTION}\n  {IMPORT_COT_ARG} <file> [--history]\n      {IMPORT_COT_DESCRIPTION}\n  {IMPORT_COT_RELEASED_ARG} <file.csv>\n      {IMPORT_COT_RELEASED_DESCRIPTION}\n  {IMPORT_LOT_SIZES_ARG} <file.csv> | --list\n      {IMPORT_LOT_SIZES_DESCRIPTION}\n  {FETCH_FX_SWAPS_ARG} [--from <date>] [--to <date>] [--history]\n      {FETCH_FX_SWAPS_DESCRIPTION}\n  {EXPORT_LAKE_ARG} [--to <date>] [--instruments <id,id,...>] [--out <dir>]\n      {EXPORT_LAKE_DESCRIPTION}\n  {CALENDAR_CHECK_ARG} [--limit <n>]\n      {CALENDAR_CHECK_DESCRIPTION}\n  {CROSS_CHECK_EMIT_ARG} --runspec <file> [--instruments <id,id,...>] [--out <dir>]\n      {CROSS_CHECK_EMIT_DESCRIPTION}\n  {CROSS_CHECK_DIFF_ARG} <checker-dir> <engine-dir> [--limit <n>]\n      {CROSS_CHECK_DIFF_DESCRIPTION}\n  {UPGRADE_STRATEGIES_ARG} [--check]\n      {UPGRADE_STRATEGIES_DESCRIPTION}\n  {STRIP_STRATEGY_LOTS_ARG} [--check]\n      {STRIP_STRATEGY_LOTS_DESCRIPTION}\n  {COPY_SLOTS_TO_RUNS_ARG} [--check]\n      {COPY_SLOTS_TO_RUNS_DESCRIPTION}\n  {STRIP_STRATEGY_SLOTS_ARG} [--check]\n      {STRIP_STRATEGY_SLOTS_DESCRIPTION}\n  {SPLIT_STRATEGY_EXITS_ARG} [--check]\n      {SPLIT_STRATEGY_EXITS_DESCRIPTION}\n  {UNIVERSE_STRATEGY_CLAUSES_ARG} [--check]\n      {UNIVERSE_STRATEGY_CLAUSES_DESCRIPTION}\n  {AUTOSTART_ARG} <on | off | status>\n      {AUTOSTART_DESCRIPTION}\n  {PROVIDER_ARG} {provider_synopsis}\n      {PROVIDER_DESCRIPTION}\n  {OPERATION_ARG} status | follow <id,id,...|all> <on | off> [--from <day>] --yes | check <id,id,...|all> | switch <id> [name=value ...] --yes\n      {OPERATION_DESCRIPTION}\n"
    ));
    text.push_str(
        "\n`quantsdig mcp --read-only` serves only status, doctor and the Strategy tools that do not save.\n`quantsdig mcp` does not serve install and update (they run the binary of the directory they are given); `quantsdig mcp --with-install` does.\nThe home is QUANTSDIG_HOME (default ~/.qrp-rs); the port is QUANTSDIG_PORT (default 8000). QRP_HOME and QRP_PORT, their names before, are still read, and so is the command's old name `qrp`.\n",
    );
    text
}

const SERVE_DEMO_DESCRIPTION: &str = "Run the Service of a public demo in the foreground (for a container whose process is the Service; `start` leaves the Service behind and returns): it makes the layout of the home and the file `public-demo` when they are not there, listens on every interface at QUANTSDIG_PORT (default 8000) and answers only the calls of the demo's table (a trial of the currency rules, the made-up pair DIG/JPY, Strategies saved and watched; no credentials, settings, accounts, orders or data fetch), with limits on trials and on what is kept. It ends when it is signalled. The demo's data is made up (docs/spec/runtime.md 1.6.3).";

const RELAYOUT_DESCRIPTION: &str = "Publish the Data Plane again as a new view whose per-instrument daily segments hold one calendar month each, so that a Preview maps only the months it reads. Values do not change. The replaced files and view stay on disk until the next fetch publishes. Safe while the Service runs; a running fetch is waited for. Does nothing when the layout is already by month.";

const QQL_TRIED_DESCRIPTION: &str = "Compare the ledger of tries (qql/tried.jsonl) with the rows the query history gives and print the counts (check), or write the ledger again from the history (rebuild). Reads no market data and prints no values.";

const SEAL_DESCRIPTION: &str = "Keep the Data Plane's J-Quants relations (daily_market, daily_adjustment, classification, daily_valuation, fins) encrypted on disk, with a key kept outside the data root (macOS: login keychain; Windows: a file under <home>/keys protected for the user; elsewhere: an owner-only file under <home>/keys), so that a copy of the data root cannot be read on another machine or by another user. `on` publishes the view again with those files encrypted and `off` with them plain; nothing is fetched and no value changes. `status` tells which it is. The replaced files stay on disk until the next fetch publishes. Reading encrypted files costs time and memory (a column is decrypted when it is first read). Safe while the Service runs; a running fetch is waited for. A build from before this refuses an encrypted Data Plane as outdated: turn it `off` before going back to such a build.";

const REFETCH_FINS_DESCRIPTION: &str = "Build the 決算短信 rows (fins) again from J-Quants: one fins/summary and one fins/earnings-date request per calendar day the plan serves (about 3,650 requests for 5 years, at the rate limit), then one publish of the rows that differ. For rows built by a build that read an answer wrongly (before 2026-12-06 the next year's profit forecast of a full-year report was not taken). No other relation is asked or written, and the format stays. The values of the changed rows change, so results that read them change from the earliest changed day (stored states are cut back from it). A session with a day the source refuses keeps its rows. Needs the J-Quants key. Safe while the Service runs; a fetch can run during the requests. Take a copy of data-plane/ before, to go back.";
const FETCH_STANDARD_DESCRIPTION: &str = "Fetch what the J-Quants Standard plan adds (信用取引残高 margin_interest, 業種別空売り比率 short_ratio, 空売り残高報告 short_positions, 日々公表信用取引残高 margin_alert, the indices' bars index_bars) for the sessions already fetched, after the plan was raised: six requests per session of the Data Plane's calendar from the later of --from and the subscription's first day through --to (about 7,300 requests for 5 years, at the rate limit of credentials/jquants-rate-limit), published once per calendar month, oldest first. No other relation is asked or written, and the format stays. Results that read margin_*, sector_short_*, alert_*, short_pos_* or sector_index_* change from the earliest day a row is added for (stored states are cut back from it). Stops at once when the plan serves none of the requests (Free, Light). A day whose answer is refused or rejected is left out and counted, one line per request. A run cut short is run again: rows already there publish nothing. Needs the J-Quants key. Safe while the Service runs; a fetch waits while a month is asked. Take a copy of data-plane/ before, to go back.";
const UPGRADE_DESCRIPTION: &str = "Bring a Data Plane of an earlier format (2 to 12) to the current one (13; 14 when encrypted) without fetching it all again: from 2, one J-Quants equities/master request per day of the instrument classification adds the 貸借信用区分 (margin_code); from 3, one fins/summary request per calendar day builds the 決算短信 rows (fins); from 5, one fins/earnings-date request per calendar day adds the announced dates of the results (決算発表予定日) to them. Every other file, the change log and the stored states stay as they are. Needs the J-Quants key and takes the requests at its rate limit (about 1,200 and 1,830 days in 5 years). Publishes nothing until every day is answered; a failure leaves the view as it was. Safe while the Service runs (its reads fail as outdated until it publishes); a running fetch is waited for. From 7 (or its encrypted layout 8) to 9 (10), the relations margin_interest and short_ratio are added empty: nothing is asked of a source, no file is written again, and the view before stays on disk until the next fetch publishes (writing its number back to data-plane/CURRENT and going back to the build before restores it). From 9 (or its encrypted layout 10) to 13 (14), the 決算短信 rows (fins) get the columns of the cash flows (cfo, cfi, cff, cash_eq); from 11 (or 12), the columns of the statement (accounting_standard, consolidated, restated, statement_no): nothing is asked of a source, the fins files are written again with those columns unknown and every other value as it was, and the view before stays on disk the same way; `quantsdig refetch-fins` then fills the columns from J-Quants. Does nothing when the format is already current.";

const BUILD_DERIVED_DESCRIPTION: &str = "Bring the derived store (data/derived) up to the fetched day: the states of the saved Strategies' and Features' expressions that let a Preview of recent days start from them instead of replaying the history. The daily fetch does this after it publishes; run it after an update or to build the store the first time. The states of the saved definitions are kept whatever their size; states no saved definition has reached for 30 days are removed. No new states are written while the free disk under the data root is below 10 GB (QRP_DERIVED_MIN_FREE_GB); the report then warns. Previews give the same results with or without it. Safe while the Service runs; another build is waited for. Prints one JSON report.";

const BACKFILL_DELISTING_DESCRIPTION: &str = "Add the delisting decisions (発表日) of the past years to a Data Plane that was filled from the current 指定履歴 page only: reads JPX's yearly pages of 指定履歴 (01-archives-NN.html, 2022 on) and of 上場廃止銘柄一覧, and stores the decisions beside the rows already there (rows are only added; none is changed or removed). Run once after the update that brought this command. Does nothing when the Data Plane already has a decision dated before this year; stores nothing unless every yearly page of 指定履歴 was read. Needs no key; takes about a dozen page requests, 3 seconds apart. Safe while the Service runs; a running fetch is waited for.";

/// Reads the past years' 指定履歴 and stores the decisions (`delisting::backfill_history`).
const BACKFILL_SUPERVISION_DESCRIPTION: &str = "Add the 監理銘柄 (確認中・審査中) designations and releases of the past years to the Data Plane as the relation supervision_events (docs/spec/data.md §4.11): reads JPX's yearly pages of 指定履歴 (01-archives-NN.html, 2022 on) and the current page, and stores each designation and release as an event usable from the next session. Rows are only added (a new relation; none is changed or removed, no other relation is touched). Run once after the update that brought this command; running it again stores nothing new. Stores nothing unless every yearly page and the current page was read. Needs no key; takes about five page requests, 3 seconds apart. Safe while the Service runs; a running fetch is waited for.";

const EXPORT_LAKE_DESCRIPTION: &str = "Write the price-side relations (daily_market, daily_adjustment, calendar, classification, delisting_notices, supervision_events) as NDJSON for the external cross-check (docs/spec/cross-check.md): every row through `--to` (default: all), of `--instruments` (default: all), into `--out` (default: QUANTSDIG_HOME/exports/lake-<date>; it must be empty or not exist). Reads the published view only. The files are a copy of the J-Quants data: private use only, never put them in a repository, a shared folder or the cloud, and delete them when J-Quants is cancelled (README.txt beside them says so). Run by a person or CI; show an AI only the checker's summary of differences, not these files. Safe while the Service runs.";

const CROSS_CHECK_EMIT_DESCRIPTION: &str = "Give the engine's answers for a RunSpec (runspec/v1, from POST /api/strategies/runspec): entry_lit.ndjson (the Entry-lit instruments per day) and trades.ndjson (the all-buy trades) of docs/spec/cross-check.md, followed one instrument at a time through the `instruments` path with no costs, cash or slots, over `--instruments` (default: all) into `--out` (default: QUANTSDIG_HOME/exports/engine-<date>; it must be empty or not exist). Reads the published view only; prints the counts and the instruments the trace refused. The output holds derived J-Quants data: private use only, never in a repository, a shared folder or the cloud; delete it when J-Quants is cancelled. Run by a person or CI; show an AI only the diff summary.";

const CROSS_CHECK_DIFF_DESCRIPTION: &str = "Compare two cross-check outputs (the checker's and the engine's directories, each with entry_lit.ndjson and trades.ndjson): prints one JSON with the counts per side, the counts only one side has, the trades whose sells differ, and the first `--limit` (default 20) of each. Dates and instruments are compared exactly; no number is. This summary is what an AI may be shown.";

const UPGRADE_STRATEGIES_DESCRIPTION: &str = "Convert the saved Strategy versions written role by role (declarations, filter, entry, exit, ...) into scripts (docs/spec/strategy.md §2.2), in place. Each version is lifted to a script and lowered again, and the lowered roles must be the saved ones (the same text up to blanks, the same numbers) or nothing is written and the first version that differs is reported. `--check` only checks. Versions that are already scripts are left alone, so it can be run again. Stop the Service first and keep a backup of the data root: the version files are rewritten (the old role-by-role form is not kept).";

const STRIP_STRATEGY_LOTS_DESCRIPTION: &str = "Take `minimum_purchasable_lots` out of the saved Strategy versions (the minimum lots belong to the operation, not the Strategy: docs/spec/strategy.md §2.1). Each value is first appended to strategies/removed_minimum_lots.ndjson (strategy_id, version, minimum_purchasable_lots), then the version file is rewritten without it; a version whose rewrite would differ in anything else is reported and nothing is written. `--check` only checks. Versions without the key are left alone, so it can be run again. Stop the Service first and keep a backup of the data root: the version files are rewritten.";

const COPY_SLOTS_TO_RUNS_DESCRIPTION: &str = "Give each operation and each Paper Trading the holding limit (`max_positions`, `max_position_ratio`) of the Strategy version it ran, before `strip-strategy-slots` takes the limit out of the Strategy versions (the holding limit belongs to the run: docs/spec/strategy.md §2.1). Each written run is first appended to operations/slots_copied.ndjson or tradings/slots_copied.ndjson. A run whose versions held different limits, or that holds another limit already, is reported and nothing is written. `--check` only checks. Running it again changes nothing. Stop the Service first and keep a backup of the data root.";

const STRIP_STRATEGY_SLOTS_DESCRIPTION: &str = "Take `max_positions` and `max_position_ratio` out of the saved Strategy versions (the holding limit belongs to the run, not the Strategy: docs/spec/strategy.md §2.1). Each value is first appended to strategies/removed_slots.ndjson (strategy_id, version, max_positions, max_position_ratio), then the version file is rewritten without them; a version whose rewrite would differ in anything else is reported and nothing is written. `--check` only checks. Versions without the keys are left alone, so it can be run again. Stop the Service first and keep a backup of the data root: the version files are rewritten. The values are not copied into any operation by this command.";

const OPERATION_DESCRIPTION: &str = "Work with the operations of the running Service (docs/spec/operations.md): `status` lists each operation's Strategy, the version in force (and the newer one waiting, when it could not be switched to) and whether it follows the Strategy's latest version; `follow <ids|all> on|off` makes the operations follow it, or keep the version in force, from the next day not yet recorded (or from `--from`, a later day), the same as the operation screen's setting. A recorded day never changes; a version of another structure is not switched to and is shown as waiting, and so is a version that does not declare a parameter the operation uses (its value would stop having any effect). `check` shows, without writing, what a switch to the latest version would do to each parameter value (carried, no longer used, given the declared default); `switch <id> [name=value ...]` then makes that switch from the next day not yet recorded, with the values given to names of the new version. `follow` and `switch` need --yes. The Service must be running.";
const PROVIDER_DESCRIPTION: &str = "Work with the account/market providers of the running Service (docs/spec/provider.md §10.1), the same as the providers screen: `status` lists each provider's approval, preparation and connection (three separate facts); `doctor` lists one fact per item (found / not found / not known: approval, settings, preparation, socket, connection, spec); `install` runs the `files` and `check` steps the approved declaration lists (placing files under providers/<name>/app/ only; a `venv` step is refused); `start` connects an approved, prepared provider (a declared `launch` starts the provider if it is absent); `stop` closes the connection and does not connect again until `start` (the provider is not killed). `install` and `start` need --yes after you have seen on the approval screen what is placed. `history <name>` lists the market datasets the provider declares; `history <name> <market> <dataset> <symbol> [--from <instant>] [--to <instant>]` prints the plan (nothing is asked of the provider and nothing is stored), and with --yes takes the bars in. `data <name>` lists the datasets of observations (series) the provider declares, with the relation each becomes or why it is not used; `data <name> <dataset>` prints the plan (nothing is asked of the provider and nothing is stored); `data <name> <dataset> --yes` takes the rows in, and prints how many were added, how many had the same value and were not added, and how many had no publication time and are not read; `--period-from` and `--period-to` read a period by hand again (rows are read from their publication time, which can change what past instants show). `history` and `data` need --terms-ok too when the declaration's `terms.storable` is CONDITIONAL and you have read its conditions. The Service must be running; the command finds it through QUANTSDIG_HOME (the desktop app on Windows keeps its home under %LOCALAPPDATA%\\io.github.quantsdig.studio\\home, so set QUANTSDIG_HOME to that folder when you call the command from a shell).";

const AUTOSTART_DESCRIPTION: &str = "Make the Service start when the user logs in to the Mac (macOS only): `on` writes a LaunchAgent for this QUANTSDIG_HOME (~/Library/LaunchAgents/com.quantsdig.service.<home>.plist) that runs `quantsdig start` of the build that is current at that login, with the QUANTSDIG_HOME and QUANTSDIG_PORT it was given, and loads it, which runs `quantsdig start` now (it fails harmlessly when the Service is already running); `off` unloads and removes the agent and leaves a running Service as it is; `status` says whether the agent is loaded. It does not restart a Service that stopped or crashed, and `quantsdig stop` keeps it stopped until the next login. `update` and `rollback` need no change to the agent.";

const UNIVERSE_STRATEGY_CLAUSES_DESCRIPTION: &str = "Write again the saved Strategy versions whose `import primary` line carries a population clause (`markets`, `sectors`, `scales`, `price`): the clause becomes a `universe(…)` line (docs/spec/dsl.md §5), the population is the same, so the results do not change. Each version's script as it was is first appended to strategies/universe_clauses.ndjson, then the version file is rewritten; a version whose rewrite would differ in anything but that is reported and nothing is written. `--check` only checks and lists the versions. Versions without a clause are left alone, so it can be run again. Stop the Service first and keep a backup of the data root: the version files are rewritten.";
const SPLIT_STRATEGY_EXITS_DESCRIPTION: &str = "Write again the saved Strategy versions whose `exit(…)` reads the position (docs/spec/strategy.md §4.5): the terms that read it become `exit_held(…)`, the terms of the market stay in `exit(…)`. Each version's script as it was is first appended to strategies/exit_split.ndjson with `changes_results` (true when the terms of the market that stay in `exit(…)` now stop a buy, so the version's results may differ), then the version file is rewritten; a version whose rewrite would differ in anything but the Exit's terms is reported and nothing is written. `--check` only checks and lists the versions whose results may change. Versions that already lower are left alone, so it can be run again. Stop the Service first and keep a backup of the data root: the version files are rewritten.";

/// `import-lot-sizes <file.csv> | --list`: adds the file's trading units to the Data Plane's
/// `jpx.lot_size.v1`, or prints what it keeps.
fn import_lot_sizes(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let [arg] = args[..] else {
        return Err(Error::Op(format!(
            "usage: quantsdig {IMPORT_LOT_SIZES_ARG} <file.csv> | --list"
        )));
    };
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let plane = qrp_data::DataPlane::new(&data_root);
    let data = |error: qrp_data::Error| Error::Op(format!("data plane: {error}"));
    if arg != "--list" {
        let text = std::fs::read_to_string(arg).context(|| format!("read {arg}"))?;
        let rows = qrp_data::parse_lot_sizes(&text).map_err(Error::Op)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_micros()).unwrap_or(i64::MAX)
            });
        let added = qrp_data::add_lot_sizes(&plane, &rows, now).map_err(data)?;
        say!(
            out,
            "lot sizes: {} rows added, {} already told ({})",
            added.added,
            added.same,
            qrp_data::LOT_SIZE_RELATION
        );
        return Ok(());
    }
    let view = plane.open_view().map_err(data)?;
    say!(out, "code,from,shares");
    for row in qrp_data::lot_sizes(&view) {
        say!(
            out,
            "{},{},{}",
            row.code,
            row.from,
            row.shares
                .map(|shares| shares.to_string())
                .unwrap_or_default()
        );
    }
    Ok(())
}

/// `import-policy-rates <file.csv> [--history]`: adds the file's rates to
/// `series/policy_rate.csv` of the data root and says what was added.
fn import_policy_rates(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let (file, history) = match args[..] {
        [file] => (file, false),
        [file, "--history"] | ["--history", file] => (file, true),
        _ => {
            return Err(Error::Op(format!(
                "usage: quantsdig {IMPORT_POLICY_RATES_ARG} <file.csv> [--history]"
            )));
        }
    };
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let text = std::fs::read_to_string(file).context(|| format!("read {file}"))?;
    let known = if history {
        qrp_data::RatesKnown::NextDay
    } else {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        qrp_data::RatesKnown::From(qrp_data::Date((now / 86_400) as i32).next())
    };
    let path = qrp_data::PolicyRates::path(&data_root);
    let mut rates =
        qrp_data::PolicyRates::open(&data_root).context(|| format!("read {}", path.display()))?;
    let imported = rates.import(&text, known).map_err(Error::Op)?;
    if !imported.added.is_empty() {
        rates
            .write(&data_root)
            .context(|| format!("write {}", path.display()))?;
    }
    say!(
        out,
        "policy rates: {} rows added, {} already told ({})",
        imported.added.values().sum::<usize>(),
        imported.already,
        path.display()
    );
    for (currency, date) in rates.through() {
        say!(
            out,
            "  {currency}: {} rows added, {} rows kept, through {date}",
            imported.added.get(currency).copied().unwrap_or(0),
            rates.rows(currency).len()
        );
    }
    Ok(())
}

/// `import-fx-ref <file.csv> [--history]`: adds the file's reference rates to
/// `series/fx_ref_ecb.csv` of the data root and says what was added (no value is printed).
fn import_fx_reference(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let (file, history) = match args[..] {
        [file] => (file, false),
        [file, "--history"] | ["--history", file] => (file, true),
        _ => {
            return Err(Error::Op(format!(
                "usage: quantsdig {IMPORT_FX_REF_ARG} <file.csv> [--history]"
            )));
        }
    };
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let text = std::fs::read_to_string(file).context(|| format!("read {file}"))?;
    let known = if history {
        qrp_data::RatesKnown::NextDay
    } else {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        qrp_data::RatesKnown::From(qrp_data::Date((now / 86_400) as i32).next())
    };
    let path = qrp_data::FxReference::path(&data_root);
    let mut reference =
        qrp_data::FxReference::open(&data_root).context(|| format!("read {}", path.display()))?;
    let imported = reference.import(&text, known).map_err(Error::Op)?;
    if imported.added + imported.changed > 0 {
        reference
            .write(&data_root)
            .context(|| format!("write {}", path.display()))?;
    }
    let through = reference
        .through()
        .map_or_else(|| "no date".to_owned(), |date| date.to_string());
    say!(
        out,
        "reference rates: {} dates added, {} dates told differently (a row added for each), {} already told; {} currencies, {} rows kept, through {through} ({})",
        imported.added,
        imported.changed,
        imported.already,
        reference.currencies().len(),
        reference.rows().len(),
        path.display()
    );
    Ok(())
}

/// `import-cot <file> [--history]`: adds the file's reports to `series/cot.csv` of the data
/// root and says what was added (no value is printed).
fn import_cot(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let (file, history) = match args[..] {
        [file] => (file, false),
        [file, "--history"] | ["--history", file] => (file, true),
        _ => {
            return Err(Error::Op(format!(
                "usage: quantsdig {IMPORT_COT_ARG} <file> [--history]"
            )));
        }
    };
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let text = std::fs::read_to_string(file).context(|| format!("read {file}"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let today = qrp_data::Date((now / 86_400) as i32);
    let known = if history {
        qrp_data::CotKnown::History
    } else {
        qrp_data::CotKnown::From(today.next())
    };
    let path = qrp_data::Cot::path(&data_root);
    let mut cot = qrp_data::Cot::open(&data_root).context(|| format!("read {}", path.display()))?;
    let waiting = cot.unreleased();
    let imported = cot.import(&text, known).map_err(Error::Op)?;
    // The dates this import brought that no record tells of: seen today, unless they are
    // the past's (`--history`), which wait for their record.
    let mut observed = 0;
    if !history {
        let released_path = qrp_data::CotReleased::path(&data_root);
        let mut released = qrp_data::CotReleased::open(&data_root)
            .context(|| format!("read {}", released_path.display()))?;
        for date in cot.unreleased() {
            if !waiting.contains(&date) && released.observe(date, today) {
                observed += 1;
            }
        }
        if observed > 0 {
            released
                .write(&data_root)
                .context(|| format!("write {}", released_path.display()))?;
            cot = cot.released_by(released);
        }
    }
    if imported.added + imported.changed > 0 {
        cot.write(&data_root)
            .context(|| format!("write {}", path.display()))?;
    }
    let through = cot
        .through()
        .map_or_else(|| "no date".to_owned(), |date| date.to_string());
    say!(
        out,
        "commitments of traders: {} reports added, {} reports told differently or completed (a row added for each), {} already told, {} rows of other markets left; {} rows kept, through {through} ({}); {observed} dates recorded as first seen today, {} dates not read for want of the day they came out on ({IMPORT_COT_RELEASED_ARG})",
        imported.added,
        imported.changed,
        imported.already,
        imported.other_markets,
        cot.rows().len(),
        path.display(),
        cot.unreleased().len()
    );
    Ok(())
}

/// `import-cot-released <file.csv>`: adds the days the reports came out on to
/// `series/cot_released.csv` of the data root and says what was added.
fn import_cot_released(file: &str, out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let text = std::fs::read_to_string(file).context(|| format!("read {file}"))?;
    let path = qrp_data::CotReleased::path(&data_root);
    let mut released =
        qrp_data::CotReleased::open(&data_root).context(|| format!("read {}", path.display()))?;
    let (added, already) = released.add(&text).map_err(Error::Op)?;
    if added > 0 {
        released
            .write(&data_root)
            .context(|| format!("write {}", path.display()))?;
    }
    let cot = qrp_data::Cot::open(&data_root)
        .context(|| format!("read {}", qrp_data::Cot::path(&data_root).display()))?;
    say!(
        out,
        "days the commitments of traders came out on: {added} dates added, {already} already recorded; {} dates recorded ({}); {} dates of reports kept are not read for want of a record",
        released.len(),
        path.display(),
        cot.unreleased().len()
    );
    Ok(())
}

/// `export-lake [--to <date>] [--instruments <id,id,...>] [--out <dir>]`
/// (`qrp_data::export::export_cross_check`).
fn export_lake(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let usage = || {
        Error::Op(
            "usage: quantsdig export-lake [--to <YYYY-MM-DD>] [--instruments <id,id,...>] [--out <dir>]"
                .into(),
        )
    };
    let (mut to, mut instruments, mut dir) = (None, None, None);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(usage)?;
        match *flag {
            "--to" => to = Some(qrp_data::Date::parse(value).ok_or_else(usage)?),
            "--instruments" => instruments = Some(value.split(',').collect::<Vec<&str>>()),
            "--out" => dir = Some(std::path::PathBuf::from(value)),
            _ => return Err(usage()),
        }
    }
    let to = to.unwrap_or_else(|| qrp_data::Date::parse("2100-01-01").expect("a date"));
    let dir = dir.unwrap_or_else(|| {
        let today = clock::jst_day_hour(clock::now_secs()).0;
        home.root().join("exports").join(format!("lake-{today}"))
    });
    let view = qrp_data::DataPlane::new(&data_root)
        .open_view()
        .map_err(|e| Error::Op(format!("data plane: {e}")))?;
    let counts = qrp_data::export::export_cross_check(&view, instruments.as_deref(), to, &dir)
        .map_err(|e| Error::Io(format!("export to {}", dir.display()), e))?;
    say!(
        out,
        "wrote {} ({} daily_market, {} daily_adjustment, {} calendar, {} classification, {} delisting_notices, {} supervision_events rows)",
        dir.display(),
        counts.daily_market,
        counts.daily_adjustment,
        counts.calendar,
        counts.classification,
        counts.delisting_notices,
        counts.supervision_events
    );
    say!(out, "{}", qrp_data::export::NOTICE);
    Ok(())
}

/// `cross-check-emit --runspec <file> [--instruments <id,id,...>] [--out <dir>]`
/// (`qrp_qql::cross_check::emit`).
fn cross_check_emit(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let usage = || {
        Error::Op(
            "usage: quantsdig cross-check-emit --runspec <file> [--instruments <id,id,...>] [--out <dir>]"
                .into(),
        )
    };
    let (mut runspec, mut only, mut dir) = (None, None, None);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(usage)?;
        match *flag {
            "--runspec" => runspec = Some(std::path::PathBuf::from(value)),
            "--instruments" => {
                only = Some(value.split(',').map(str::to_owned).collect::<Vec<String>>())
            }
            "--out" => dir = Some(std::path::PathBuf::from(value)),
            _ => return Err(usage()),
        }
    }
    let runspec = runspec.ok_or_else(usage)?;
    let text = std::fs::read_to_string(&runspec)
        .map_err(|e| Error::Io(format!("read {}", runspec.display()), e))?;
    let spec: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| Error::Op(format!("{} is not JSON: {e}", runspec.display())))?;
    let dir = dir.unwrap_or_else(|| {
        let today = clock::jst_day_hour(clock::now_secs()).0;
        home.root().join("exports").join(format!("engine-{today}"))
    });
    let mut view = qrp_data::DataPlane::new(&data_root)
        .open_view()
        .map_err(|e| Error::Op(format!("data plane: {e}")))?;
    let started = std::time::Instant::now();
    let emitted = qrp_qql::cross_check::emit(&mut view, &spec, only.as_deref())
        .map_err(|e| Error::Op(format!("{}: {}", e.code, e.message)))?;
    emitted
        .write(&dir)
        .map_err(|e| Error::Io(format!("write {}", dir.display()), e))?;
    say!(
        out,
        "wrote {} ({} days, {} lit, {} trades, {} instruments refused by the trace; {:.1} s)",
        dir.display(),
        emitted.days.len(),
        emitted.days.iter().map(|d| d.2.len()).sum::<usize>(),
        emitted.trades.len(),
        emitted.skipped.len(),
        started.elapsed().as_secs_f64()
    );
    for (id, code) in emitted.skipped.iter().take(20) {
        say!(out, "refused {id}: {code}");
    }
    Ok(())
}

/// `cross-check-diff <checker-dir> <engine-dir> [--limit <n>]` (`qrp_qql::cross_check::diff`).
fn cross_check_diff(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let usage = || {
        Error::Op(
            "usage: quantsdig cross-check-diff <checker-dir> <engine-dir> [--limit <n>]".into(),
        )
    };
    let (checker, engine, limit) = match args {
        [a, b] => (a, b, 20),
        [a, b, "--limit", n] => (a, b, n.parse().map_err(|_| usage())?),
        _ => return Err(usage()),
    };
    let summary = qrp_qql::cross_check::diff(Path::new(checker), Path::new(engine), limit)
        .map_err(|e| Error::Io("cross-check-diff".into(), e))?;
    say!(out, "{summary:#}");
    Ok(())
}

fn upgrade_strategies(write: bool, out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let report = qrp_strategy::StrategyStore::new(&data_root)
        .upgrade(write)
        .map_err(Error::Op)?;
    say!(
        out,
        "{} Strategies: {} versions {}, {} already scripts",
        report.strategies,
        report.converted,
        if write {
            "converted"
        } else {
            "can be converted (checked, nothing written)"
        },
        report.already
    );
    Ok(())
}

fn strip_strategy_lots(write: bool, out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let report = qrp_strategy::StrategyStore::new(&data_root)
        .remove_minimum_lots(write)
        .map_err(Error::Op)?;
    say!(
        out,
        "{} Strategies: {} versions carry minimum_purchasable_lots ({} values {}), {} already without it",
        report.strategies,
        report.carrying,
        report.recorded,
        if write {
            "recorded in strategies/removed_minimum_lots.ndjson; the keys removed"
        } else {
            "would be recorded (checked, nothing written)"
        },
        report.already
    );
    Ok(())
}

fn strip_strategy_slots(write: bool, out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let report = qrp_strategy::StrategyStore::new(&data_root)
        .remove_slots(write)
        .map_err(Error::Op)?;
    say!(
        out,
        "{} Strategies: {} versions carry max_positions or max_position_ratio ({} values {}), {} already without them",
        report.strategies,
        report.carrying,
        report.recorded,
        if write {
            "recorded in strategies/removed_slots.ndjson; the keys removed"
        } else {
            "would be recorded (checked, nothing written)"
        },
        report.already
    );
    Ok(())
}

fn copy_slots_to_runs(write: bool, out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let slots = qrp_strategy::StrategyStore::new(&data_root)
        .slots_by_version()
        .map_err(Error::Op)?;
    let operations = qrp_strategy::OperationStore::new(&data_root);
    let tradings = qrp_strategy::TradingStore::new(&data_root);
    // Check both first: nothing is written unless every run agrees with its versions.
    let checked = [
        (
            "operations",
            operations.copy_slots(&slots, false).map_err(Error::Op)?,
        ),
        (
            "tradings",
            tradings.copy_slots(&slots, false).map_err(Error::Op)?,
        ),
    ];
    let conflicts: Vec<String> = checked
        .iter()
        .flat_map(|(_, r)| r.conflicts.clone())
        .collect();
    let reports = if write && conflicts.is_empty() {
        [
            (
                "operations",
                operations.copy_slots(&slots, true).map_err(Error::Op)?,
            ),
            (
                "tradings",
                tradings.copy_slots(&slots, true).map_err(Error::Op)?,
            ),
        ]
    } else {
        checked
    };
    for (name, report) in &reports {
        say!(
            out,
            "{name}: {} looked at, {} {} a limit, {} already hold it, {} ran versions without a limit",
            report.runs,
            report.copied.len(),
            if write && conflicts.is_empty() {
                "given (recorded in slots_copied.ndjson)"
            } else {
                "would be given (checked, nothing written)"
            },
            report.already,
            report.unlimited
        );
        for (id, n) in &report.copied {
            say!(out, "  {id}: max_positions {n}");
        }
        for conflict in &report.conflicts {
            say!(out, "  NOT WRITTEN {conflict}");
        }
    }
    if !conflicts.is_empty() {
        return Err(Error::Op(
            "some runs disagree with their versions: nothing was written".to_owned(),
        ));
    }
    Ok(())
}

fn split_strategy_exits(write: bool, out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let report = qrp_strategy::StrategyStore::new(&data_root)
        .split_exits(write)
        .map_err(Error::Op)?;
    say!(
        out,
        "{} Strategies: {} versions {} ({} of them may change their results), {} already split, {} saved before scripts",
        report.strategies,
        report.converted,
        if write {
            "written again (recorded in strategies/exit_split.ndjson)"
        } else {
            "can be written again (checked, nothing written)"
        },
        report.changes_results.len(),
        report.already,
        report.before_scripts
    );
    let list = |versions: &[(String, u32)]| {
        versions
            .iter()
            .map(|(id, version)| format!("{id}/{version}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !report.changes_results.is_empty() {
        say!(out, "results may change: {}", list(&report.changes_results));
    }
    if !report.comments_lost.is_empty() {
        say!(
            out,
            "a comment inside exit(…) was dropped: {}",
            list(&report.comments_lost)
        );
    }
    Ok(())
}

fn universe_strategy_clauses(write: bool, out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let report = qrp_strategy::StrategyStore::new(&data_root)
        .move_clauses_to_universe(write)
        .map_err(Error::Op)?;
    say!(
        out,
        "{} Strategies: {} versions {}, {} without a clause, {} saved before scripts",
        report.strategies,
        report.converted,
        if write {
            "written again (recorded in strategies/universe_clauses.ndjson)"
        } else {
            "can be written again (checked, nothing written)"
        },
        report.already,
        report.before_scripts
    );
    if !report.versions.is_empty() {
        let list = report
            .versions
            .iter()
            .map(|(id, version)| format!("{id}/{version}"))
            .collect::<Vec<_>>()
            .join(", ");
        say!(out, "versions: {list}");
    }
    Ok(())
}

fn backfill_delisting_history(out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let providers = fetch::Providers::from_env().map_err(Error::Op)?;
    let today = clock::jst_day_hour(clock::now_secs()).0;
    match delisting::backfill_history(&data_root, &providers.jpx, today)? {
        delisting::Backfill::Done => say!(
            out,
            "the Data Plane already has decisions dated before this year; nothing read"
        ),
        delisting::Backfill::Added {
            history_pages,
            list_pages,
            decisions,
            failures,
        } => {
            say!(
                out,
                "stored the past decisions: {history_pages} yearly pages of 指定履歴 ({decisions} decisions), {list_pages} yearly pages of 上場廃止銘柄一覧"
            );
            for failure in failures {
                say!(
                    out,
                    "page not read (the end of the yearly pages, or a failure): {failure}"
                );
            }
        }
    }
    Ok(())
}

/// Reads the past years' 指定履歴 and stores the 監理銘柄 events
/// (`delisting::backfill_supervision`).
fn backfill_supervision_history(out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let providers = fetch::Providers::from_env().map_err(Error::Op)?;
    let done = delisting::backfill_supervision(&data_root, &providers.jpx)?;
    say!(
        out,
        "stored the supervision events: {} new events from {} designations ({} yearly pages of 指定履歴 and the current page)",
        done.events,
        done.designations,
        done.history_pages
    );
    for failure in done.failures {
        say!(
            out,
            "page not read (the end of the yearly pages, or a failure): {failure}"
        );
    }
    Ok(())
}

/// Brings the derived store up to the current view for the saved definitions
/// (`derived::update`, docs/spec/data.md §4.8).
fn build_derived_store(out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let report = derived::update(&data_root)?;
    say!(out, "{report}");
    Ok(())
}

/// Compares the ledger of tries with the query history, or writes it again from the history
/// (`qql::tried_ledger`, docs/spec/qql.md §5).
fn qql_tried(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let rebuild = match args {
        ["check"] => false,
        ["rebuild"] => true,
        _ => {
            return Err(Error::Op(format!(
                "usage: quantsdig {QQL_TRIED_ARG} <check | rebuild>"
            )));
        }
    };
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let said = qql::tried_ledger(&data_root, rebuild)
        .map_err(|error| Error::Op(format!("the ledger of tries: {error}")))?;
    say!(out, "{said}");
    Ok(())
}

/// `move-series [--dry-run | --back]`: `qrp_data::sync_series` and `qrp_data::read_series_files`
/// (docs/spec/data.md §4.24). Says counts only.
fn move_series(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let (dry_run, back) = match args {
        [] => (false, false),
        ["--dry-run"] => (true, false),
        ["--back"] => (false, true),
        _ => {
            return Err(Error::Op(format!(
                "usage: quantsdig {MOVE_SERIES_ARG} [--dry-run | --back]"
            )));
        }
    };
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    if back {
        qrp_data::read_series_files(&data_root)
            .context(|| "write series/declared.json".to_owned())?;
        say!(
            out,
            "the series files are read again; the relations stay and are not read"
        );
        return Ok(());
    }
    let plane = qrp_data::DataPlane::new(&data_root);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_micros()).unwrap_or(i64::MAX)
        });
    let started = std::time::Instant::now();
    let synced = qrp_data::sync_series(&plane, &data_root, now, dry_run)
        .map_err(|error| Error::Op(format!("data plane: {error}")))?;
    for series in &synced {
        say!(
            out,
            "{} -> {}: {} rows in the file, {} held, {} {}; {}",
            series.series.file(),
            series.series.relation(),
            series.file_rows,
            series.held,
            series.added,
            if dry_run { "to add" } else { "added" },
            match (series.read, dry_run) {
                (true, _) => "the relation is read",
                (false, true) => "the file is read",
                (false, false) => "the file is read (the relation does not tell the same)",
            }
        );
    }
    say!(out, "{} ms", started.elapsed().as_millis());
    Ok(())
}

/// After an import wrote a series file: while the data root's series are read from their
/// relations (`move-series`, and no `move-series --back` since), adds the file's new rows to
/// them, so that the views go on reading the relations (docs/spec/data.md §4.24). After
/// `--back` an import leaves the relations alone: the files stay what is read. The file is what the import wrote
/// either way: when the relations cannot be brought up to date, the views read the files,
/// and this says so without failing the import.
fn follow_moved_series(out: &mut dyn Write) -> Result<()> {
    let data_root = Home::resolve()?.data_root();
    if !qrp_data::series_followed(&data_root) {
        return Ok(());
    }
    let plane = qrp_data::DataPlane::new(&data_root);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_micros()).unwrap_or(i64::MAX)
        });
    match qrp_data::sync_series(&plane, &data_root, now, false) {
        Ok(synced) => {
            // The series whose file tells of anything.
            let kept: Vec<_> = synced
                .iter()
                .filter(|series| series.file_rows > 0)
                .collect();
            say!(
                out,
                "relations: {} rows added; {} of {} series are read from their relations",
                synced.iter().map(|series| series.added).sum::<usize>(),
                kept.iter().filter(|series| series.read).count(),
                kept.len()
            );
        }
        Err(error) => say!(
            out,
            "relations: not brought up to date ({error}); the series files are read"
        ),
    }
    Ok(())
}

/// Seals the Data Plane's paid relations or makes them plain again
/// (`qrp_data::DataPlane::seal`, docs/spec/data.md §4.14).
fn seal_data_plane(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let on = match args {
        ["on"] => Some(true),
        ["off"] => Some(false),
        ["status"] => None,
        _ => {
            return Err(Error::Op(format!(
                "usage: quantsdig {SEAL_ARG} <on | off | status>"
            )));
        }
    };
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let plane = qrp_data::DataPlane::new(&data_root);
    let failed = |error: qrp_data::Error| Error::Op(format!("data plane: {error}"));
    let Some(on) = on else {
        say!(
            out,
            "{}",
            if plane.sealed() {
                "on: the J-Quants relations are kept encrypted"
            } else {
                "off: the Data Plane is plain"
            }
        );
        return Ok(());
    };
    let state = if on { "encrypted" } else { "plain" };
    match plane.seal(on).map_err(failed)? {
        qrp_data::Publication::Unchanged => {
            say!(out, "the J-Quants relations are {state}; nothing published")
        }
        qrp_data::Publication::Published { view, .. } => say!(
            out,
            "published view {view} with the J-Quants relations {state} (the replaced files stay until the next fetch publishes)"
        ),
    }
    Ok(())
}

/// Publishes the current Data Plane view again laid out by calendar month
/// (`qrp_data::DataPlane::relayout`, docs/spec/data.md §3).
fn relayout_data_plane(out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let plane = qrp_data::DataPlane::new(&data_root);
    let failed = |error: qrp_data::Error| Error::Op(format!("data plane: {error}"));
    let before = plane.open_view().map_err(failed)?.number();
    if before == 0 {
        say!(out, "the Data Plane is empty; nothing to lay out");
        return Ok(());
    }
    match plane.relayout().map_err(failed)? {
        qrp_data::Publication::Unchanged => {
            say!(
                out,
                "view {before} is already laid out by month; nothing published"
            )
        }
        qrp_data::Publication::Published { view, .. } => say!(
            out,
            "published view {view} laid out by month (view {before} and its files stay until the next fetch publishes)"
        ),
    }
    Ok(())
}

/// Upgrades the Data Plane of an earlier format to the current one with the J-Quants
/// `equities/master` (format 2 to 3), `fins/summary` (3 to 4, and 4 to 5) and `fins/earnings-date` (5 to 6) answer of each day
/// (`qrp_data::DataPlane::upgrade`, docs/spec/data.md §3): one request per day instead of
/// fetching every relation again.
fn upgrade_data_plane(out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    // The places under the data root that are a Data Plane of their own (places.rs): the
    // synthetic demo (`demo/`, runtime.md 1.6) and the made-up pair's (`synth-fx`, 1.6.2, its
    // rows are invented: brought up with no request).
    for (place, done) in places::bring_all_up(&data_root) {
        match (place, done) {
            ("demo", "upgraded") => say!(
                out,
                "the synthetic demo's Data Plane was upgraded to the current format"
            ),
            ("demo", "retry") => say!(
                out,
                "the synthetic demo's Data Plane could not be upgraded now (see the log): it is kept as it is and the next start tries again"
            ),
            ("demo", _) => say!(
                out,
                "the synthetic demo was in a format that cannot be upgraded here: given up for the real data (set up the data on the data settings screen)"
            ),
            (_, "upgraded") => say!(
                out,
                "the made-up pair's own Data Plane (synth-fx) was upgraded to the current format"
            ),
            _ => say!(
                out,
                "the made-up pair's own Data Plane (synth-fx) was made again (its history is taken in again from the time alone)"
            ),
        }
    }
    let providers = fetch::Providers::from_env().map_err(Error::Op)?;
    let started = std::time::Instant::now();
    let mut on_day = |days: usize| {
        if days.is_multiple_of(100) {
            eprintln!(
                "quantsdig: {days} requests answered (equities/master, fins/summary, fins/earnings-date)"
            );
        }
    };
    let upgraded = fetch::upgrade(&data_root, &providers.jquants, &mut on_day).map_err(
        |failure| match failure {
            fetch::UpgradeFailure::Data(error) => Error::Op(format!("data plane: {error}")),
            fetch::UpgradeFailure::Fetch(code) => Error::Op(format!("fetch: {code}")),
        },
    )?;
    let requests = providers.jquants.sent();
    let seconds = started.elapsed().as_secs_f64();
    match upgraded {
        qrp_data::Upgrade::Unchanged => say!(
            out,
            "the Data Plane is empty or already in the current format; nothing published"
        ),
        qrp_data::Upgrade::Upgraded { view, margin, fins } => {
            let margin = match margin {
                Some(m) => format!(
                    "; classification: {} days ({} before the subscription's first day, left NULL), {} rows, {} with margin_code, {} answered rows not held",
                    m.days, m.unanswered, m.rows, m.with_margin, m.ignored
                ),
                None => String::new(),
            };
            match fins {
                Some(fins) => say!(
                    out,
                    "published view {view} in the current format: {requests} requests, {seconds:.0} s; fins: {} days ({} not served), {} disclosures, {} announced dates of results ({} days not served), {} rows ({} kept from the days the source no longer serves), {} disclosures of instruments not held{margin}",
                    fins.days,
                    fins.unanswered,
                    fins.disclosures,
                    fins.schedules,
                    fins.schedules_unanswered,
                    fins.rows,
                    fins.kept,
                    fins.ignored
                ),
                None => say!(
                    out,
                    "published view {view} in the current format: no request (the relations added since begin empty; the fins files are written again with the cash flow and statement columns unknown, which `quantsdig refetch-fins` fills); until the next publish, writing {} back to data-plane/CURRENT restores the view of the earlier format",
                    view - 1
                ),
            }
        }
    }
    Ok(())
}

/// Builds `fins` again from the J-Quants answers of every day the plan serves
/// (`fetch::refetch_fins`, docs/spec/data.md §4.10).
fn refetch_fins(out: &mut dyn Write) -> Result<()> {
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let providers = fetch::Providers::from_env().map_err(Error::Op)?;
    let started = std::time::Instant::now();
    let mut on_day = |days: usize| {
        if days.is_multiple_of(100) {
            eprintln!("quantsdig: {days} days asked (fins/summary, fins/earnings-date)");
        }
    };
    let done =
        fetch::refetch_fins(&data_root, &providers.jquants, &mut on_day).map_err(|failure| {
            match failure {
                fetch::UpgradeFailure::Data(error) => Error::Op(format!("data plane: {error}")),
                fetch::UpgradeFailure::Fetch(code) => Error::Op(format!("fetch: {code}")),
            }
        })?;
    let published = match done.view {
        Some(view) => format!("published view {view}"),
        None => "every row built equals the published one; nothing published".to_owned(),
    };
    let r = done.rebuilt;
    say!(
        out,
        "{published}: {} requests, {:.0} s; {} days asked ({} refused), {} disclosures, {} announced dates of results, {} sessions built again ({} left as they were), {} rows built, {} rows removed, {} disclosures of instruments not held",
        providers.jquants.sent(),
        started.elapsed().as_secs_f64(),
        done.days,
        done.unanswered,
        r.disclosures,
        r.schedules,
        r.sessions,
        r.sessions_left,
        r.rows,
        r.removed,
        r.ignored
    );
    Ok(())
}

/// `fetch-standard [--from <date>] [--to <date>]`: asks the Standard plan's relations for the
/// sessions already fetched (`fetch::fetch_standard`, docs/spec/data.md §4.17).
fn fetch_standard(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let usage =
        || Error::Op("usage: quantsdig fetch-standard [--from <date>] [--to <date>]".into());
    let (mut from, mut to) = (None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let day = rest
            .next()
            .and_then(|value| qrp_data::Date::parse(value))
            .ok_or_else(usage)?;
        match *flag {
            "--from" => from = Some(day),
            "--to" => to = Some(day),
            _ => return Err(usage()),
        }
    }
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let providers = fetch::Providers::from_env().map_err(Error::Op)?;
    let started = std::time::Instant::now();
    providers.jquants.take_spent();
    let mut on_month = |month: &str, sessions: usize| {
        eprintln!("quantsdig: {month} done, {sessions} sessions asked");
    };
    let done = fetch::fetch_standard(&data_root, &providers.jquants, from, to, &mut on_month)
        .map_err(|failure| match failure {
            fetch::UpgradeFailure::Data(error) => Error::Op(format!("data plane: {error}")),
            fetch::UpgradeFailure::Fetch(code) => Error::Op(format!("fetch: {code}")),
        })?;
    let told = |request: &fetch::StandardRequest| {
        if request.answered {
            format!(
                "{} rows, {} days refused, {} days rejected{}",
                request.rows,
                request.days_refused,
                request.days_rejected,
                if request.stopped {
                    ", stopped after rejected answers"
                } else {
                    ""
                }
            )
        } else {
            "not served".to_owned()
        }
    };
    say!(
        out,
        "{} sessions asked, {} views published: {} requests, {:.0} s",
        done.sessions,
        done.views,
        providers.jquants.sent(),
        started.elapsed().as_secs_f64()
    );
    for (request, (endpoint, parameter)) in done.requests.iter().zip(fetch::STANDARD_REQUESTS) {
        say!(out, "  {endpoint} ({parameter}): {}", told(request));
    }
    // Where the time went: counts and seconds only.
    let spent = providers.jquants.take_spent();
    let all = fetch::spent_in_all(&spent);
    let seconds = |time: std::time::Duration| time.as_secs_f64();
    let elapsed = started.elapsed();
    let requesting = all.paced + all.answering + all.waited;
    say!(
        out,
        "time: {} answers of 429 and {:.0} s waited to send again, {:.0} s keeping the spacing, {:.0} s from sending to the answer read, {:.0} s reading and publishing",
        all.rate_limited,
        seconds(all.waited),
        seconds(all.paced),
        seconds(all.answering),
        seconds(elapsed.saturating_sub(requesting))
    );
    for (endpoint, one) in &spent {
        say!(
            out,
            "  {endpoint}: {} requests, {} of 429 ({:.0} s waited), {:.0} s spacing, {:.0} s answering",
            one.requests,
            one.rate_limited,
            seconds(one.waited),
            seconds(one.paced),
            seconds(one.answering)
        );
    }
    Ok(())
}

/// Places the dist as the current release and creates the data root.
fn install(home: &Home, dist: &Path, out: &mut dyn Write) -> Result<()> {
    let dist = Dist::open(dist)?;
    home.create_layout()?;
    let _ops = home.lock_ops()?;
    if let Some(current) = home.pointer(CURRENT)? {
        return Err(Error::Op(format!(
            "already installed (build {current}); use `quantsdig update <dist-dir>`"
        )));
    }
    home.add_release(&dist)?;
    home.set_pointer(CURRENT, Some(&dist.build_id))?;
    demo::install(&dist.dir, &home.data_root())?;
    say!(
        out,
        "installed build {} in {}",
        dist.build_id,
        home.root().display()
    );
    say!(
        out,
        "next: run `quantsdig start`, then open the URL it prints and set up the data on the data settings screen (/setup)"
    );
    Ok(())
}

/// Makes the dist current and keeps the replaced release as the only previous generation.
/// A running Service is restarted on the same port with the new release.
fn update(home: &Home, dist: &Path, out: &mut dyn Write) -> Result<()> {
    let dist = Dist::open(dist)?;
    let _ops = home.lock_ops()?;
    let current = home.current()?;
    if dist.build_id == current {
        return Err(Error::Op(format!("build {current} is already current")));
    }
    let stopped = service::stop(home)?;
    home.add_release(&dist)?;
    home.set_pointer(PREVIOUS, Some(&current))?;
    home.set_pointer(CURRENT, Some(&dist.build_id))?;
    prune(home, out)?;
    say!(out, "updated build {current} -> {}", dist.build_id);
    // A demo placed by the previous build is in its Data Plane format (runtime.md 1.6).
    match demo::refresh(&dist.dir, &home.data_root())? {
        demo::Refresh::Unchanged => {}
        demo::Refresh::Recreated => say!(
            out,
            "the synthetic demo was in the previous data format: replaced with this build's"
        ),
        demo::Refresh::Dropped => say!(
            out,
            "the synthetic demo was in the previous data format and this build carries none: set up the data on the data settings screen (/setup)"
        ),
    }
    restart(home, stopped, out)
}

/// Makes the previous generation current. There is no generation before it, so a second
/// rollback fails.
fn rollback(home: &Home, out: &mut dyn Write) -> Result<()> {
    let _ops = home.lock_ops()?;
    let current = home.current()?;
    let Some(previous) = home.pointer(PREVIOUS)? else {
        return Err(Error::Op("no previous build to roll back to".into()));
    };
    let stopped = service::stop(home)?;
    home.set_pointer(CURRENT, Some(&previous))?;
    home.set_pointer(PREVIOUS, None)?;
    prune(home, out)?;
    say!(out, "rolled back build {current} -> {previous}");
    restart(home, stopped, out)
}

/// Deletes the releases no pointer names. One that cannot be deleted is said and left (the
/// next `update` / `rollback` tries again): the version is already switched.
fn prune(home: &Home, out: &mut dyn Write) -> Result<()> {
    for (path, error) in home.prune_releases()? {
        say!(
            out,
            "could not remove the replaced release {} ({error}); it is left and removed by the next update or rollback",
            path.display()
        );
    }
    Ok(())
}

/// Starts the Service again on the port it had, when `update` / `rollback` stopped it.
fn restart(home: &Home, stopped: Option<service::Stopped>, out: &mut dyn Write) -> Result<()> {
    if let Some(stopped) = stopped {
        report_interrupted(&stopped, Some(stopped.info.port), out)?;
        let info = service::start(home, stopped.info.port)?;
        say!(
            out,
            "restarted the Service (pid {}, port {})",
            info.pid,
            info.port
        );
    }
    Ok(())
}

/// The Service port: `QUANTSDIG_PORT` (or `QRP_PORT`, its name before), or `DEFAULT_PORT`
/// when it is not set.
fn service_port() -> Result<u16> {
    match home::variable(home::PORT_VARS)? {
        Some(text) => {
            let text = text.to_string_lossy();
            text.parse()
                .map_err(|_| Error::Op(format!("QUANTSDIG_PORT={text} is not a port number")))
        }
        None => Ok(DEFAULT_PORT),
    }
}

fn start(home: &Home, out: &mut dyn Write) -> Result<()> {
    let _ops = home.lock_ops()?;
    let current = home.current()?;
    if let Some(info) = home.running_service()? {
        return Err(Error::Op(format!(
            "the Service is already running (pid {}, port {})",
            info.pid, info.port
        )));
    }
    let port = service_port()?;
    let info = service::start(home, port)?;
    say!(
        out,
        "started build {current} (pid {}, http://127.0.0.1:{})",
        info.pid,
        info.port
    );
    Ok(())
}

/// Stops the Service. Succeeds when none is running, since the Service is then stopped.
fn stop(home: &Home, out: &mut dyn Write) -> Result<()> {
    let _ops = home.lock_ops()?;
    match service::stop(home)? {
        Some(stopped) => {
            say!(out, "stopped the Service (pid {})", stopped.info.pid);
            report_interrupted(&stopped, None, out)?;
        }
        None => {
            // Said with the home looked in: a shell without `QUANTSDIG_HOME` looks in `.qrp-rs`, not in
            // the desktop app's home, and "not running" must not read as "stopped".
            say!(
                out,
                "the Service is not running (looked in {})",
                home.root().display()
            );
            if let Some(app) = home.app_home_elsewhere() {
                say!(
                    out,
                    "the desktop app's home is {}, another one: set QUANTSDIG_HOME to it to stop the app's Service from here, or choose 終了 (quit) in the app's tray menu",
                    app.display()
                );
            }
        }
    }
    Ok(())
}

/// Names the tasks a stop made `FAILED` (`INTERRUPTED`), when there were any, and where to
/// resume them: the data settings screen of the Service on `port`, or after `quantsdig start`.
fn report_interrupted(
    stopped: &service::Stopped,
    port: Option<u16>,
    out: &mut dyn Write,
) -> Result<()> {
    if stopped.interrupted > 0 {
        say!(
            out,
            "{} running task(s) are FAILED (INTERRUPTED); {}",
            stopped.interrupted,
            resume_hint(port)
        );
    }
    Ok(())
}

/// Where a `FAILED` fetch task is resumed: the data settings screen.
fn resume_hint(port: Option<u16>) -> String {
    match port {
        Some(port) => format!("resume on http://127.0.0.1:{port}/setup"),
        None => "resume on the data settings screen (/setup) after `quantsdig start`".to_owned(),
    }
}

fn source_name(source: queue::Source) -> &'static str {
    match source {
        queue::Source::Jquants => "jquants",
        queue::Source::Boj => "boj",
        queue::Source::Fred => "fred",
    }
}

fn origin_name(origin: queue::Origin) -> &'static str {
    match origin {
        queue::Origin::Confirm => "confirmed on the screen",
        queue::Origin::Daily => "daily",
        queue::Origin::Resume => "resumed",
    }
}

/// The `COMPLETED` task of `source` that finished last (by finish time, then by id; a task
/// without a finish time counts as the oldest).
fn last_completed(tasks: &[queue::Task], source: queue::Source) -> Option<&queue::Task> {
    tasks
        .iter()
        .filter(|t| t.source == source && t.state == queue::State::Completed)
        .max_by(|a, b| {
            (a.finished_at.is_some(), &a.finished_at, a.id).cmp(&(
                b.finished_at.is_some(),
                &b.finished_at,
                b.id,
            ))
        })
}

/// The most failed tasks not yet resumed that `status` names, newest first.
const SHOWN_FAILED: usize = 5;

fn status(home: &Home, out: &mut dyn Write) -> Result<()> {
    let current = home.current()?;
    let previous = home.pointer(PREVIOUS)?;
    say!(out, "current: {current}");
    say!(out, "previous: {}", previous.as_deref().unwrap_or("none"));
    let service = home.running_service()?;
    match &service {
        Some(info) => say!(
            out,
            "service: running (pid {}, http://127.0.0.1:{})",
            info.pid,
            info.port
        ),
        None => say!(out, "service: stopped"),
    }
    // The URL to open from another device, when a reverse proxy is configured.
    if let Ok(text) = std::fs::read_to_string(home.public_origin_file()) {
        match api::public_authority(&text) {
            Ok(authority) => say!(out, "public: https://{authority} (read at start)"),
            Err(error) => say!(out, "public: {error}"),
        }
    }
    // The LAN networks, when the screen is opened to the home LAN.
    if let Ok(text) = std::fs::read_to_string(home.lan_access_file()) {
        let port = service.as_ref().map_or(0, |info| info.port);
        match lan::Lan::parse(&text, port) {
            Ok(lan) => say!(
                out,
                "lan: {} (read at start; view, try, save and delete)",
                lan.describe()
            ),
            Err(error) => say!(out, "lan: {error}"),
        }
    }
    // The public demo, when `public-demo` exists.
    if let Ok(text) = std::fs::read_to_string(home.public_demo_file()) {
        match public_demo::PublicDemo::parse(&text) {
            Ok(_) => say!(
                out,
                "public demo: on (read at start; every interface, only the calls of its table; the made-up pair DIG/JPY)"
            ),
            Err(error) => say!(out, "public demo: {error}"),
        }
    }
    // The remote entry (a second loopback port for the tailnet), when `remote-entry` exists.
    if let Ok(text) = std::fs::read_to_string(home.remote_entry_file()) {
        let port = service.as_ref().map_or(0, |info| info.port);
        match remote::Remote::parse(&text, port) {
            Ok(remote) => say!(
                out,
                "remote: 127.0.0.1:{} for {} (read at start; {}; {})",
                remote.port,
                remote.origin(),
                if remote.read_only {
                    "read-only: QQL and Strategy list"
                } else {
                    "QQL, Strategy list, save and delete"
                },
                // Whether the file is there, never what it holds.
                if home.remote_token_file().exists() {
                    "remote-token: every call needs it"
                } else {
                    "remote-token: none"
                }
            ),
            Err(error) => say!(out, "remote: {error}"),
        }
    }
    let queue = Queue::new(&home.data_root());
    let tasks = queue.tasks()?;
    // Whether the daily fetch kept running, without opening the screen: the Queue's last
    // COMPLETED task of each source.
    for source in [queue::Source::Jquants, queue::Source::Boj] {
        match last_completed(&tasks, source) {
            Some(task) => say!(
                out,
                "last fetch {}: #{} {}..{} ({}), finished {}",
                source_name(source),
                task.id,
                task.from,
                task.to,
                origin_name(task.origin),
                task.finished_at.as_deref().unwrap_or("at an unknown time")
            ),
            None => say!(out, "last fetch {}: none completed", source_name(source)),
        }
    }
    say!(out, "{}", daily_line(home, service.is_some())?);
    if let Some(line) = compute_line(&setup::daily(&home.data_root())?) {
        say!(out, "{line}");
    }
    let counts = queue.counts()?;
    say!(
        out,
        "queue: queued {}, running {}, failed {}",
        counts.queued,
        counts.running,
        counts.failed
    );
    // A FAILED task stays FAILED after it is resumed, so the count alone does not say whether
    // anything is left to do. Name the ones not resumed.
    let unresumed: Vec<queue::Task> = tasks
        .into_iter()
        .rev()
        // A task of a retired source is not resumed.
        .filter(|t| {
            t.state == queue::State::Failed
                && t.resumed_by.is_none()
                && t.source != queue::Source::Fred
        })
        .collect();
    if counts.failed > 0 && unresumed.is_empty() {
        say!(out, "failed tasks: all resumed; nothing to do");
    }
    for task in unresumed.iter().take(SHOWN_FAILED) {
        let source = source_name(task.source);
        let through = match task.completed_through {
            Some(day) => format!("published through {day}"),
            None => "nothing published yet".to_owned(),
        };
        say!(
            out,
            "failed #{} {source} {}..{}: {} at {}, {through}; {}",
            task.id,
            task.from,
            task.to,
            task.reason.as_deref().unwrap_or("unknown reason"),
            task.finished_at.as_deref().unwrap_or("an unknown time"),
            match &task.retry_at {
                Some(at) => format!("retries by itself at {at} (retry {})", task.attempt + 1),
                None => resume_hint(service.as_ref().map(|info| info.port)),
            }
        );
    }
    if unresumed.len() > SHOWN_FAILED {
        say!(
            out,
            "... and {} older failed task(s) not resumed",
            unresumed.len() - SHOWN_FAILED
        );
    }
    say!(out, "{}", derived::size_line(&home.data_root()));
    say!(out, "{}", derived_states(home).1);
    Ok(())
}

/// [`derived::states_line`] of the home, against the day its daily compute recorded.
fn derived_states(home: &Home) -> (bool, String) {
    let data_root = home.data_root();
    let computed = setup::daily(&data_root)
        .ok()
        .and_then(|daily| daily.compute.map(|run| run.day));
    derived::states_line(&data_root, computed)
}

/// Whether the daily fetch is on and when it next runs, as `status` shows it.
fn daily_line(home: &Home, service_running: bool) -> Result<String> {
    let daily = setup::daily(&home.data_root())?;
    if !daily.enabled {
        return Ok("daily fetch: off (turn it on on the data settings screen, /setup)".to_owned());
    }
    let hour = daily::hour_of(&daily);
    let when = match daily::next_run(&daily, clock::now_secs()) {
        daily::NextRun::At(day) => format!("next run {day} {hour}:00 JST"),
        daily::NextRun::Due(day) => format!("next run now (due since {day} {hour}:00 JST)"),
        daily::NextRun::Retry(at) => {
            let (day, _) = clock::jst_day_hour(at);
            let minutes = at.rem_euclid(86_400) / 60 + 9 * 60;
            format!(
                "waiting for the day's data, next check {day} {:02}:{:02} JST",
                minutes / 60 % 24,
                minutes % 60
            )
        }
    };
    let only_while = if service_running {
        ""
    } else {
        "; it runs only while the Service runs (`quantsdig start`)"
    };
    Ok(format!("daily fetch: on, {when}{only_while}"))
}

/// The daily compute's state as `status` shows it (docs/spec/data.md §1.1): from which hour
/// it is due, what it last did, and when a failed one is run again. `None` while the daily
/// fetch is off.
fn compute_line(daily: &setup::Daily) -> Option<String> {
    if !daily.enabled {
        return None;
    }
    let hour = compute::hour_of(daily);
    let last = match &daily.compute {
        None => "none yet".to_owned(),
        Some(run) => {
            let again = match (run.outcome.as_str(), run.retry_at) {
                (compute::DONE, _) => String::new(),
                (_, Some(at)) => {
                    let (day, hour) = clock::jst_day_hour(at);
                    let minute = at.rem_euclid(3600) / 60;
                    format!(", next try {day} {hour:02}:{minute:02} JST")
                }
                (_, None) => ", given up for this day".to_owned(),
            };
            format!(
                "{} {} (attempt {}) at {}{again}",
                run.day, run.outcome, run.attempts, run.at
            )
        }
    };
    Some(format!(
        "daily compute: from {hour:02}:00 JST after the fetched day; last {last}"
    ))
}

/// The line that says which shipped providers the installed build lacks: `scripts/make-dist.sh
/// --without-connectors` leaves `connectors-not-included.txt` (`connectors not included: gmo-fx,
/// gmo-coin`) in the dist. A dist made with `--connectors-dir` leaves `connectors.json` instead
/// (what the connectors were built from, scripts/dist-check.mjs): the line names them and their
/// versions. None for a build that has neither (the connectors built from the tree itself).
fn connectors_line(home: &Home, build_id: &str) -> Option<String> {
    let release = home.release(build_id);
    if let Some(line) = connectors_built_line(&release) {
        return Some(line);
    }
    let text = std::fs::read_to_string(release.join("connectors-not-included.txt")).ok()?;
    let names = text
        .lines()
        .next()?
        .strip_prefix("connectors not included:")?
        .trim();
    (!names.is_empty()).then(|| format!("connectors: not included in this build ({names})"))
}

/// `connectors: gmo-fx 0.7.1, gmo-coin 0.4.0 (built from the sources given with --connectors-dir)` from
/// the `connectors.json` of a release. A file that is not that shape says nothing.
fn connectors_built_line(release: &Path) -> Option<String> {
    let text = std::fs::read_to_string(release.join("connectors.json")).ok()?;
    let record: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mut names = Vec::new();
    for entry in record.get("connectors")?.as_array()? {
        let name = entry.get("name")?.as_str()?;
        let version = entry.get("version")?.as_str()?;
        names.push(format!("{name} {version}"));
    }
    (!names.is_empty()).then(|| {
        format!(
            "connectors: {} (built from the sources given with --connectors-dir)",
            names.join(", ")
        )
    })
}

/// Checks that the Service runs, that it runs the installed build, and that it reads the Data
/// Plane. Prints one line per check and fails when any check fails.
fn doctor(home: &Home, out: &mut dyn Write) -> Result<()> {
    let current = home.current()?;
    let mut checks: Vec<(bool, String)> = Vec::new();
    match home.running_service()? {
        None => {
            checks.push((
                false,
                "running: the Service is not running (run `quantsdig start`)".to_owned(),
            ));
            checks.push((false, "build: not checked (no Service)".to_owned()));
            checks.push((false, "data plane: not checked (no Service)".to_owned()));
        }
        Some(info) => {
            checks.push((
                true,
                format!("running: pid {}, port {}", info.pid, info.port),
            ));
            match service::health(info.port) {
                Err(error) => {
                    checks.push((false, format!("build: {error}")));
                    checks.push((false, format!("data plane: {error}")));
                }
                Ok(health) => {
                    checks.push(if health.build_id == current {
                        (true, format!("build: {current}"))
                    } else {
                        (
                            false,
                            format!(
                                "build: the Service runs {} but {current} is installed",
                                health.build_id
                            ),
                        )
                    });
                    checks.push(if health.data_root_readable {
                        (true, "data plane: readable".to_owned())
                    } else {
                        (false, "data plane: not readable".to_owned())
                    });
                }
            }
        }
    }
    for (ok, message) in &checks {
        say!(out, "{} {message}", if *ok { "ok  " } else { "FAIL" });
    }
    // Not a check either: a dist made without the shipped providers says which, so that an empty
    // list of providers is not read as a fault.
    if let Some(line) = connectors_line(home, &current) {
        say!(out, "info {line}");
    }
    // Not a check: the store is never needed for a result (a low disk is a warning).
    say!(out, "info {}", derived::size_line(&home.data_root()));
    // Nor is this: a definition whose states the daily compute left behind gives the same
    // results, later (it computes the days before its period again).
    let (behind, line) = derived_states(home);
    say!(out, "{} {line}", if behind { "warn" } else { "info" });
    // Nor are the live currency rates that could not be taken in (counts from the minute lines
    // of the log, no price; docs/spec/qql.md 2.9e).
    let window = 60;
    let now = clock::now_millis() as i64;
    if let Some((warn, line)) =
        fx_live::recent_trouble(&home.data_root(), now, window * 60_000).line(window)
    {
        say!(out, "{} {line}", if warn { "warn" } else { "info" });
    }
    // Not a check either: a fact about the last answers, for a person to look into
    // (docs/spec/data.md §2.3).
    for line in fetch::absent_fields(&home.data_root()) {
        say!(out, "warn {line}");
    }
    let failed = checks.iter().filter(|(ok, _)| !ok).count();
    if failed > 0 {
        return Err(Error::Op(format!("doctor: {failed} check(s) failed")));
    }
    Ok(())
}

/// The help and the commands the binary takes cannot drift apart without a test saying so (the provider commands `history` and `data`
/// were taken but not in the help; Windows users found no way to take a series in).
#[cfg(test)]
mod help_matches_commands {
    use super::*;

    /// Commands the binary takes that the help leaves out on purpose, with why.
    const HIDDEN: [(&str, &str); 1] = [(
        "handbook-data",
        "the handbook build reads it (scripts/build-handbook.mjs); it is not something a person runs",
    )];

    /// The `…_ARG` constants of this file whose value is a string, and the fetch of the swaps (whose value is in its own module).
    fn commands() -> Vec<String> {
        let mut names = vec![fx_swaps::ARG.to_owned()];
        for line in include_str!("main.rs").lines() {
            let Some(rest) = line.strip_prefix("const ") else {
                continue;
            };
            let Some((name, value)) = rest.split_once(": &str = ") else {
                continue;
            };
            if name.ends_with("_ARG") && value.starts_with('"') && value.ends_with("\";") {
                names.push(value[1..value.len() - 2].to_owned());
            }
        }
        names
    }

    #[test]
    fn every_command_is_in_the_help_or_hidden_on_purpose() {
        let help = help();
        let names = commands();
        assert!(names.len() > 25, "the constants were not found: {names:?}");
        for name in &names {
            let listed =
                help.contains(&format!("\n  {name}\n")) || help.contains(&format!("\n  {name} "));
            match HIDDEN.iter().find(|(hidden, _)| hidden == name) {
                Some((_, why)) => assert!(
                    !listed,
                    "{name} is in the help now: take it out of HIDDEN (it was left out because {why})"
                ),
                None => assert!(
                    listed,
                    "{name} is taken by the binary but not in `quantsdig help`: add it to help(), or to HIDDEN with the reason"
                ),
            }
        }
    }

    #[test]
    fn the_help_gives_the_provider_usage_whole_and_every_verb_the_command_takes() {
        let help = help();
        assert!(
            help.contains(&format!("\n  {PROVIDER_ARG} {}\n", provider_cli::SYNOPSIS)),
            "{help}"
        );
        // The arms of `provider_cli::run`: `["status"`, `["history", name, …` and `[verb @ ("install" | "start"), …`.
        let source = include_str!("provider_cli.rs");
        let source = &source[..source
            .find("#[cfg(test)]")
            .expect("the tests start somewhere")];
        let mut verbs = Vec::new();
        for line in source.lines() {
            let pattern = match line.strip_prefix("        [") {
                Some(rest) if rest.starts_with('"') || rest.starts_with("verb @ (") => {
                    rest.split(" =>").next().unwrap_or("")
                }
                _ => continue,
            };
            verbs.extend(pattern.split('"').skip(1).step_by(2).map(str::to_owned));
        }
        for verb in [
            "status", "doctor", "install", "start", "stop", "history", "data",
        ] {
            assert!(
                verbs.iter().any(|v| v == verb),
                "the arm of {verb} was not found in {verbs:?}"
            );
        }
        for verb in &verbs {
            assert!(
                provider_cli::SYNOPSIS
                    .split(" | ")
                    .any(|part| part.starts_with(verb.as_str())),
                "`provider {verb}` is taken but not in the usage {}",
                provider_cli::SYNOPSIS
            );
        }
        assert!(
            PROVIDER_DESCRIPTION.contains("`history") && PROVIDER_DESCRIPTION.contains("`data")
        );
    }
}
