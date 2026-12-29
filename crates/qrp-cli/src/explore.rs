//! The MCP tools for AI parameter exploration (docs/spec/runtime.md §1.3, ユーザー指示
//! 2026-10-21): list saved Strategies, check a definition, run Strategy Previews, read
//! their detail tables and save a definition as a new version. Each tool is a client of the running Service's HTTP API
//! (`/api/strategies*`, strategy.md §6), so the Preview has one implementation and the
//! Service's one-Preview-at-a-time lock. A tool returns compact JSON (as text and as
//! `structuredContent`); the per-day stream is read here and not passed on.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::home::Home;

/// Parameter sets one `strategy_preview` call runs at most.
pub const MAX_PARAMETER_SETS: usize = 20;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one read from the Service may take: the check before a Preview's stream and
/// each day of it are far shorter.
const READ_TIMEOUT: Duration = Duration::from_secs(600);

/// An exploration tool: its name, description, input schema, whether it leaves the user's
/// data unchanged and whether a repeat call gives the same answer.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub read_only: bool,
    pub idempotent: bool,
    /// Whether the remote entry's `POST /mcp` serves it. The tools asked of the Service on the screen's
    /// own port reach every route of it, so a tool whose route the remote door's list
    /// (`remote::allows`) does not name stays on this machine (`false`).
    pub remote: bool,
    schema: fn() -> Value,
}

impl Tool {
    pub fn input_schema(&self) -> Value {
        (self.schema)()
    }
}

pub const TOOLS: [Tool; 19] = [
    Tool {
        name: "handbook_search",
        description: "Look up QuantsDig's handbook (取説): what the screens do and how to use them, the data and its settings, writing a Strategy and DigScript, backtests, operations and practice, QQL, charts, 分析指標 (Features), the rules, the glossary of terms, and what to do when something goes wrong. Use it whenever the user asks how something works, where something is on the screen, what a word or a number means, or why something failed, before answering from memory: the handbook is this version's. Give `query` as a few words (Japanese works best: the handbook is in Japanese), separated by spaces; sections that hold every word come first. Returns `sections` (`chapter`, `chapter_title`, `section`, an `excerpt`, `chars`, and `page`: the address of that section of the handbook on the web, to hand to the user) and `found` (how many matched). Read a section's full text with handbook_read. Needs no running Service and no network. Cost: milliseconds. Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: handbook_search_schema,
    },
    Tool {
        name: "handbook_read",
        description: "Read QuantsDig's handbook (取説). Without arguments: the chapters (`chapter`, `title`, `chars`, their `sections`). With `chapter`: its sections and, when the chapter is short (up to 16,000 characters), its whole `text`; a longer one says so in `note` and is read a section at a time. With `chapter` and `section` (a heading as handbook_search or the chapter's `sections` give it): that section's `text` and its `page` (the address on the web, to hand to the user). The text is the handbook's Markdown without its pictures; where a chapter has a table made from the code (the DigScript functions and fields, QQL examples) the text names the tool that returns it (strategy_check with `help: true`, qql_examples). Needs no running Service and no network. Cost: milliseconds. Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: handbook_read_schema,
    },
    Tool {
        name: "strategy_list",
        description: "List the saved Strategies with every version (id, name, description; the script too once a Strategy is named), the priced data range (`data.first`, `data.last`), `data.buyable_from` (the first day an instrument can be a purchase target: before it a Preview buys nothing) and the purchase-target conditions (`settings`: budget (`target_gross_budget_jpy`: 18446744073709551615, the largest 64-bit number, is no cap: the budget follows the cash, `budget_follows_cash` true) and minimum lots, and `withholding_tax` = whether Previews withhold the tax on sells, on in new Settings; null when unset, and a Preview then fails). `fx_pairs` lists the currency pairs that hold bars with the Japan-time dates of their first and last day bar and the number of day bars (empty when none does; a currency query over a pair or period with no bar has no trade). Choose a Preview's from / to within these days, after the warm-up the expressions need. Fails when the Service is not running (run the start tool). Without arguments the versions come without their scripts (every script of every version is long): `strategy_id` gives that Strategy with its scripts, `strategy_id` with `version` only that version, and `brief: false` alone the whole list with every script (`brief: true` with `strategy_id` leaves them out again). Read the list first, then the one to work on. Cost: one HTTP request, well under a second. Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: list_schema,
    },
    Tool {
        name: "strategy_diff",
        description: "Show what a changed Strategy definition changes against a saved version, before saving it: `diff` (the lines of the two scripts in the unified form: `-` the saved line, `+` the new one, with two lines around each change), `removed` and `added` (how many lines), `same` (true when the scripts are the same text), `parameters` (`added`, `removed`, and `changed` with the kind and default before and after) and `against` (the Strategy, the version and its name). Give `definition` (the new one, as strategy_check takes it), `strategy_id`, and `version` (omit for the latest shown version). Show the result to the user when asking whether to save: it is what strategy_save would change. Does not check the new definition (strategy_check does) and saves nothing. Fails for an unknown Strategy or version (the message lists the saved ones), for scripts over 1,000 lines, and when the Service is not running. Cost: three HTTP requests, well under a second. Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: diff_schema,
    },
    Tool {
        name: "feature_list",
        description: "List the saved 分析指標 (Features): formulas the user saved with a name and versions. A callable one can be written by its name inside any Strategy role expression (strategy_check / strategy_preview / strategy_save) and any QQL expression (qql_run `let`, `where`, `measure`, `group_by`), instead of pasting its formula: `rsi(s, Period=14)` reads the latest shown version, `rsi@2(s, Period=14)` a version. Each call is replaced by the Feature's formula before the run, so it computes exactly what the pasted formula does at the same speed. Per Feature: `name` (the call name), `callable` (false, with `why_not`, when its name is not a plain identifier or is shared), `call` (an example in a Strategy's aliases: the inputs by the caller's own aliases in the order of `inputs`, then each parameter by name `Period=14`, the saved default when left out), `inputs` (interface and whether it must be given the primary), `parameters` (name, kind, default), `output` (scope and unit), `description`, `purpose`, the latest shown version's `source` (what the call stands for) and `versions` (number, hidden, saved_at). A call without a version follows the latest shown version, so a Feature the user saves again changes the Strategies that call it; pin `name@N` to keep one. A call is checked like any expression: strategy_check reports an unknown name, a wrong input or an unknown parameter with the call's position. A Strategy's `snapshot` / `track` lines cannot call a Feature yet. This only lists; feature_save saves one. Fails when the Service is not running (run the start tool). Cost: milliseconds.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: none_schema,
    },
    Tool {
        name: "strategy_check",
        description: "Check a Strategy definition without running it: diagnostics with code, message, span (character offsets in the script), `line` and `column` (from 1) and `line_text` (that line of the script; `role` says which lowered part of the Strategy it concerns: filter, entry, exit, ..., null for the declarations), the declared parameters with kind and default, the imports, the script's `variables` (name, span, kind market|position, used), the `arguments` of its calls, its `annotations` (the comments) and the resolved entry threshold. `parameters` and `imports` are empty while the script does not compile: fix the diagnostics first. An empty diagnostics list means a Preview can bind it. The `definition` schema lists the data fields and functions. With `help: true` the result also has `help`: the DigScript reference of the screen's Help (imports and fields with units, operators, declarations, roles, and each function's signature, meaning and an example), about 7 KB; `help: true` alone (no definition) needs no running Service. Otherwise fails when the Service is not running (run the start tool). Cost: milliseconds; reads no data. Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: check_schema,
    },
    Tool {
        name: "strategy_preview",
        description: "Run the Strategy Preview (a backtest on the Data Plane) for a saved version (strategy_id + version) or an inline definition, with explicit parameters, period, initial cash, commission rate, slippage, minimum lots, budget and whether the budget follows the cash (they decide the result, so the call names them; strategy_list `settings` shows the data settings' values to copy). Give `parameters` for one run, or `parameter_sets` (1 to 20 objects) to run every set with the same conditions as one sweep (what the sets share, such as an Exit without parameters and the parts with the same parameter values, is computed once; the results are those of single runs). Returns per run a summary: preview_id, final equity and cash, total return, maximum drawdown, the 3 deepest drawdowns, yearly rows, fill and order counts, `decisions` (rows of the decisions table by outcome code, NOT_QUALIFIED rows by qualification reason, and what became of the BUY signals — filled, insufficient_cash_at_open, no_open_price, cancelled, pending — and of the SELL signals), open positions, `unquoted_holdings` (holdings carried without a price row) and `unknown_cells` (as a count: Filter, Entry or Exit values the decisions could not use — a held instrument's unknown Exit, kept without an Exit, and values that could not be computed, such as a z-score of a flat price, whose instrument was skipped on that day: neither bought nor sold), `fractional_adjustments` (as a count: splits or consolidations that left a held position a fraction of a share, rounded down and the fraction paid in cash at the last close restated per new share), traded value and `costs` (`commission` is the fee only, from commission_rate; `slippage`; `tax` = the withholding tax charged on sells, a refund negative — it is already inside `final_cash`/`final_equity`/`total_return`, and `taxes_paid` is its total), `withholding_tax` (whether this run withheld tax: the Settings' choice, shown in strategy_list `settings`; qql_run portfolio takes its own `withholding_tax`, off when omitted, so compare runs of the same setting), elapsed_ms; not the daily equity curve. Runs as a job of the Service's scheduler: a single run waits for, or makes wait, a Preview started on the screen; a sweep (parameter_sets) is a batch job that pauses at its safe points for a Preview on the screen and for today's judgement, then goes on with the same results; a single run takes about as long as on the screen (about 1 s for a full period of real data), each further set of a sweep less. A run that cannot start (bad definition, parameter binding, period, missing Settings) or stops gives that run an `error` with code, message and diagnostics; the call is an error only when every run failed. A top-level `failed` (`count`, `of`, `runs`: index, `parameters`, `code`, `message`) names the failed runs. A run with 0 fills is not an error: `decisions` says why (e.g. every row NOT_QUALIFIED with UNIT_RULE_OUTSIDE_APPLICABILITY before `buyable_from` of strategy_list, or ENTRY_BELOW_THRESHOLD), and strategy_details reads the rows (outcome per instrument and day). Writes only the Service's temporary Preview area (the user's data, definitions and Settings are not changed); only the 2 newest previews' details stay readable (with parameter_sets, the last 2 runs'; each run's `details_readable` says whether strategy_details can still read it). A guide for choosing, not a rule: one Preview run is one account on one start date, and depends a lot on luck (the start date, which instruments the cash and slots happened to fit), so use it to check a Strategy that is already decided and for questions of slots, cash and start date; to adjust an Entry or Exit use qql_run kind instruments with `variants` (qql_examples `which_query`), and for the effect of luck vary the parameters (parameter_sets) and the start dates and read the spread. Fails when the Service is not running (run the start tool).",
        read_only: true,
        idempotent: false,
        remote: true,
        schema: preview_schema,
    },
    Tool {
        name: "strategy_details",
        description: "One page (at most 50 rows) of a detail table of a preview_id from strategy_preview: kind trades, orders, volume_limits (per BUY with a session volume: quantity_before the volume bound, quantity_filled, session_volume, unit; recorded false when the result has none), holdings, contributions (per valuation day and instrument), instruments (contributions added up per instrument over the period or from / to, the largest contribution first: contribution, holding_value_change, trading_cashflow, cost, buys, sells, quantity_after; with the range's total_change and cash_adjustment, which with the instruments' contributions add up to it) or decisions, with optional from / to (dates), instrument_id, status (orders) and outcome (decisions) filters. Returns page, page_rows, total and rows. In the rows of `trades`, `cost` is the commission plus the tax withheld on that sell (`tax` is the tax alone, negative when an earlier year's withholding is returned), so `cost` − `tax` is the commission; slippage is in `price`, not in `cost`. Fails with PREVIEW_EXPIRED when the preview is no longer kept (only the 2 newest are; a Service restart clears them): run the preview again. Fails when the Service is not running (run the start tool). Cost: milliseconds to a second. Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: details_schema,
    },
    Tool {
        name: "strategy_save",
        description: "Save a Strategy definition (as strategy_check / strategy_preview take it) with a one-line `name` and a `description` (both required; `description` may be an empty string), so the conclusion of an exploration is kept: without `strategy_id` as a new Strategy (version 1), with `strategy_id` as the next version of that Strategy. Saving adds a version and removes nothing: without `replaces` every earlier version stays in the change history; with `strategy_id` and `replaces` (an overwrite) the version the edit started from is left out of the history (hidden, not removed). Parameter values are not saved (a version keeps the declared defaults; give the values you chose as the defaults in the script's `$name:value` lines, or name them in the description). This call stands for the save confirmation of the Strategy screen: have the user approve it. Returns strategy_id, version and the saved definition's parameters (name, kind, default). The saved version then shows on the Strategy screen and in strategy_list, and strategy_preview runs it by strategy_id + version. Fails with the first diagnostic's code when the definition does not compile (check it with strategy_check first), INVALID_STRATEGY when the name is empty or not one line, STRATEGY_NOT_FOUND for an unknown strategy_id, and when the Service is not running (run the start tool). Cost: milliseconds.",
        read_only: false,
        idempotent: false,
        remote: true,
        schema: save_schema,
    },
    Tool {
        name: "strategy_delete",
        description: "Delete a saved Strategy (`strategy_id` of strategy_list) with all its versions and the Paper Tradings of it: they leave the lists and are not advanced any more (a marker; nothing is removed from the disk, and there is no tool that brings a deleted Strategy back). Refused while something uses the Strategy: an operation the daily batch advances (`STRATEGY_IN_USE`; stop the operation first), a currency pair it is bound to for signals, or a daily record of its signals that is on (take the binding off or turn the record off on the screen first). This call stands for the delete confirmation of the Strategy screen: have the user approve it. Returns the Strategy's id and the Tradings deleted with it.",
        read_only: false,
        idempotent: false,
        remote: true,
        schema: delete_schema,
    },
    Tool {
        name: "feature_save",
        description: "Save a 分析指標 (Feature) the user approves: `source` is what the 分析指標 screen takes in its 計算式 field (`input` declarations, then the expression; strategy_check with help: true lists the functions, handbook_read chapter 10 explains the screen), with a one-line `name`, a `description` (what the value means) and optionally a `purpose`. Without `feature_id` it is a new Feature (version 1) and its name must not be taken (not by another Feature, not by a built-in function); with `feature_id` (feature_list) it is the next version of that Feature, which keeps every earlier version. The source is compiled first, exactly as the screen's save does: a source that does not compile (an unknown name, a wrong input) is refused with the diagnostic's code and message and nothing is saved. This call stands for the save confirmation of the 分析指標 screen: have the user approve it. Once saved, the Feature is called by its name in Strategy and QQL expressions (feature_list shows the call). A call without a version follows the latest shown version, so saving again changes the Strategies that call it by name: say so to the user. Returns `feature_id` and `version`. Saved versions are never changed or removed by this tool. Cost: milliseconds.",
        read_only: false,
        idempotent: false,
        remote: true,
        schema: feature_save_schema,
    },
    Tool {
        name: "part_save",
        description: "Save a 部品 (Part: a fragment of a Strategy script that is called by name) the user approves: `source` holds `$name: value` parameters, `input primary alias: equity_bar` inputs, `name = expression` variables and `export name, ...` (the names a script may read); handbook_read chapter 10 (部品) explains it. `name` is the part's identity (letters, digits and `_`; it does not start with a digit, has no `__` and does not end with `_`; a script writes `use name(...)`), so a later version keeps it: without `part_id` it is a new Part (version 1) whose name must be free (not another Part's, not a built-in function's); with `part_id` it is the next version of that Part, under the same name. The source is compiled first, exactly as the screen's save does: a fragment that does not compile is refused with the diagnostic's code and message and nothing is saved. This call stands for the save confirmation of the 部品 screen: have the user approve it. A `use name(...)` without a version follows the latest shown version, so saving again changes the Strategies that use it: say so to the user. Returns `part_id` and `version`. Saved versions are never changed or removed by this tool. Cost: milliseconds.",
        read_only: false,
        idempotent: false,
        remote: true,
        schema: part_save_schema,
    },
    Tool {
        name: "qql_run",
        description: "Run a QQL query (the only way to read the data: never read the Data Plane or the derived store with your own scripts). `query.kind` chooses what it does: `search` (the default: a table of decision day × instrument over `period`, with `let` columns, `where`, `measure` values after the decision day, `agg` and `group_by`, where month(date) is the year and month `YYYY-MM`, not the calendar month 1 to 12), `portfolio` (a saved or inline Strategy run as an account over windows, its variants compared in one query with `vary`; one changed run of a saved version is also a `vary`, of one axis with one patch), `instruments` (a Strategy's Entry and Exit judged on each instrument alone, with `variants`, `grade`, `trade_list` and `trade_stats`), and for currency pairs `fx_search`, `fx_trial`, `fx_trial_pairs` and `fx_trial_vary`. Before writing a kind for the first time, call qql_examples with that `kind`: it returns worked queries to copy and `reference`, the kind's whole grammar (every key, function and limit, and what each refusal means). Do not guess a key: an unknown one is refused. The result also has `asked` (the `kind`, the period (`period`, or `from` and `to`), the instruments (`asset`, `assets`, `universe`) and the `frame` of your query, as you wrote them, so a result passed on says what its numbers are of; a key you left out is left out, not filled in with a default, and the canonical query is in the saved run, `run_page`), `column_units` (of a `search`: the unit of the `agg` columns it is sure of: `count`, `share_0_to_1`, `correlation`, `t_value`, and `return_fraction` (0.01 is 1%) for mean, median, std, min, max, quantile, daily_mean or daily_excess of a `measure` that is `fwd_return(h)` or `fwd_excess(h)`; of an `fx_trial`, its trade columns: `time_japan`, `price`, `return_fraction`, `pips`, `bars`, `bar_number`; a column not named has no stated unit, not a unit of none), `query_id` (the canonical query's SHA-256; the canonical query itself comes with `explain: true`, or later from qql_results with the `run_id`), the evaluator's `code` tag, the Data Plane `view`, the `settings` it ran with and `page` (`/qql/<query_id>`: the screen draws the saved result there — charts of the windows' returns, the equity curves, the split and the sells by reason for a portfolio — so hand the user that link rather than restating the rows); every run is appended to the query history. Runs as a job of the Service's scheduler. Fails with the code of the first problem (a QQL_* code, a DigScript diagnostic code naming the column, or an evaluation code such as DSL_INSUFFICIENT_HISTORY, whose error also has `earliest_from`: the first day a period can start on, or null when no start works because the warm-up needs history before the calendar's first day). Pass `explain: true` beside a `kind: \"search\"` query to get its size (decision days, universe rows, the most groups per table, the values it would hold against the limit) without running it, or beside a portfolio to get the plan instead (runs, windows, nodes evaluated, the runs the data would refuse) without running or recording anything. Each successful run has its own `run_id` and `run_page` (`/qql/run/<run_id>`, which later runs of the query do not change; `page` shows the query's latest run). The MCP result adds `page_url`, this run's page address on this machine. Which query for which question: tune an Entry or an Exit with `instruments` and its `variants`; use `portfolio` to check a Strategy already decided and for questions of slots, cash and start date, read as a distribution over parameters and start dates (qql_examples `which_query` says more). Fails when the Service is not running (run the start tool). Cost: about one Feature Preview over the period per distinct expression, all evaluated in one pass. Only reads (it appends to the history).",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: qql_schema,
    },
    Tool {
        name: "qql_examples",
        description: "Worked QQL queries to copy into qql_run, each with its purpose and how to read the result: search (IC and quintiles, the day's candidates, by market regime), feature (compare features), condition (a condition against same-day random instruments with a Strategy exit), instruments (an Entry and an Exit judged on each instrument alone, limited to markets and a price band) and portfolio (windows' distribution, grid + split for overfitting, sell reasons with Settings and limit axes, an unsaved definition); and for FX (currency pairs on BID/ASK bars) fx_search (the forward move of the bars a condition holds on), fx_trial (one rule on one pair with costs), fx_trial_pairs (the same rule over several pairs) and fx_trial_vary (a grid of a rule's values), with `fx_notes` on writing them. Also how to answer the user: hand the result's page_url, not the rows; and `which_query`, which query to use for which question (adjust an Entry or Exit with instruments variants; portfolio is for checking a decided Strategy and for slot, cash and start-date questions, read as a distribution over parameters and start dates). `kind` returns only that kind's examples and, for search, feature, condition, portfolio and instruments, `reference`: the whole grammar of that kind of query (every key, function and limit; about 1,500 to 2,000 tokens), to read before writing that kind. `skill` returns instead the text of one of this server's skills (qql-start, qql-search, qql-strategy-testing, qql-fx; and provider-build, on writing a provider of one's own): the longer guide on writing that kind of query, for a client that does not load skills itself. Needs no running Service. Cost: about 2,900 tokens for all (fewer with `kind`). Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: examples_schema,
    },
    Tool {
        name: "qql_chart",
        description: "A chart of a QQL run as an image to show in the conversation, drawn by QuantsDig from the run's saved result with the same definition as the result page (never compute or draw a chart yourself). Without `chart`: the run's charts (`id`, `title`): a search's tables grouped by one key with at most 100 groups give one bar chart per aggregate that is not a count (`<table>:<column>`, the main table is `main`); a portfolio gives `distribution` (the windows' returns per run and benchmark), `equity:<r>` (run r's equity bundle, when its series is saved), `split` and `sell_reasons:<r>`. With `chart`: the PNG (1440×810) as image content, and as text the values it draws (bars: the values; distribution: the percentiles and the windows; equity: the last session's median and 5–95% band), `file` (where the PNG is kept on this machine) and `page_url` (the run's result page). Show the image and give the page_url; read numbers from the text, not from the image. `run_id` is qql_run's `run_id`. Fails when the Service is not running (run the start tool). Cost: one image (about 1,500 tokens) and a short text; the first drawing of a chart takes up to about 0.2 s. Only reads (it keeps the PNG beside the run, removed with it).",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: chart_schema,
    },
    Tool {
        name: "qql_window",
        description: "Opens one window of a saved `portfolio` result of qql_run as a Strategy Preview under the conditions that result ran with (the query's definition, parameters, initial cash, Settings (the result's own, when the query names none: not today's Service Settings), limit on the positions, commission, slippage and tax), so a number of `rows` can be dug into: `run` is the index in the result's `runs`, `window` the index in its `rows`. It returns what strategy_preview returns for one run (preview_id, summary, decisions, `unquoted_holdings` with quantity, market_value and equity_share, open positions) plus `run`, `window` and `label` (the run's cash, Settings, limit, grid values); read the trades, orders, holdings, contributions and decisions with strategy_details on its preview_id (only the 2 newest previews' details stay readable). The window's total_return is the one in `rows`, bit for bit. A window with a holding carried without a price row has `stale_holdings` in that row of the portfolio result (and the run `stale_windows`): open it here to see the holding. Runs as a job of the Service's scheduler (about as long as one Preview of the window). Fails when the Service is not running (run the start tool). Writes only the Service's temporary Preview area.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: window_schema,
    },
    Tool {
        name: "qql_results",
        description: "The QQL runs made before (the query history), to find a result again instead of running the query once more. Without `run_id`: the newest runs first, as `runs` (`at`, `caller` = screen | ai | cli, `kind`, `query_id`, `run_id`, `outcome` = OK or the refusal's code, `elapsed_ms`, `result_digest`, `about` = the Strategy, assets and period the query names, and `page_url` = the run's result page on this machine, to hand to the user), at most `limit` (default 20, up to 50); `kind` keeps one kind of query (portfolio, instruments, search, fx_trial, fx_trial_vary, ...), `before` (an `at` of an earlier answer) gives the ones before it, and `older` says whether there may be more. With `run_id`: that run's entry with its canonical `query` and the `settings` it ran with, to change and run again with qql_run (the history keeps no rows: the result page and qql_run compute them again from the query). A refused run has no run_id. Fails for an unknown run and when the Service is not running (run the start tool). Cost: one HTTP request, milliseconds; runs nothing. Only reads.",
        read_only: true,
        idempotent: true,
        remote: true,
        schema: results_schema,
    },
    Tool {
        name: "qql_cancel",
        description: "Stops an `fx_trial_vary` that is still running (a sweep of many runs can take minutes when it has several assets). Without `job`: the sweeps going now (`job`, `total_runs`, `done`, `elapsed_ms`). With `job`: asks that sweep to stop; it stops before the next runs it would begin, and its own qql_run answers `QQL_CANCELLED` (nothing of it is saved as a result). With `job` and `finish: true` (a sweep with `narrow` only): asks it to add no more stages instead; the stage going runs to its end and its qql_run answers with the result of the same query with the stages done (saved as that query). Only sweeps can be stopped.",
        read_only: false,
        idempotent: true,
        remote: true,
        schema: cancel_schema,
    },
    Tool {
        name: "qql_sweep",
        description: "A sweep of many runs of an `fx_trial_vary` grid, past the 10,000 runs qql_run takes: worked through 1,000 runs at a time, stopped when you say, read page by page while it goes, and gone on from where it stopped. Only a grid of `vary` `values` (no `sample`, `auto`, `narrow`, `refine`, `hold`, `roll`, `chance`, `effects`, `days`, `daily`, `assets` or `stream`), up to 1,000,000 runs, and only over made-up bars (the made-up pair DIG/JPY, or the synthetic demo): over real bars it is refused (`QQL_SWEEP_REAL_DATA`) until a sweep is counted in the ledger of tries. `action`: `start` (with `query`, an `fx_trial_vary` as qql_run takes it; answers at once with the sweep's `sweep` id, `total` runs and `fingerprint` {query, data, build}; at most 2 going and 4 kept at a time, else `QQL_SWEEP_BUSY` or `QQL_SWEEP_FULL`), `status` (with `sweep`: `state` waiting | running | complete | cancelled | failed, `done` = the runs from the first that have their row, `total`, `runs_per_s`, `remaining_ms`, `peak_rss_bytes` of the Service; without `sweep`: all the sweeps), `rows` (with `sweep`: a page of the rows done, `offset`, `limit` (default 20, up to 200) and `order_by` (`<column>` or `<column> desc`, a column of `columns`; to see the best runs ask `order_by` of the column with `desc` and a small `limit`); the columns and types of qql_run's `runs`, and `complete`, `done`, `total`, `state` and the `fingerprint` on every page; while the sweep goes, the order is of the `done` runs only and changes as more finish), `cancel` (stops before the next block; the rows finished stay and `complete` is false), `resume` (goes on from the next run after a cancel, only over the same query and the same data, else the sweep fails with `QQL_SWEEP_MISMATCH`), `delete` (frees a sweep that is not going). The rows live in the Service's memory only: a Service started again knows no earlier id (`QQL_SWEEP_NOT_FOUND`), and nothing is saved or put in the query history. A sweep's rows are of its own `fingerprint`: read it again from a page before relying on a number. Fails when the Service is not running (run the start tool). Cost: a sweep is as heavy as the same runs of qql_run (a year of 1-minute bars: about 8 ms a run on 4 CPUs); reading a page is milliseconds.",
        read_only: false,
        idempotent: false,
        remote: false,
        schema: sweep_schema,
    },
];

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// The functions of the DigScript as `name(arg, arg=default)`, from the editor's Help (one
/// function table).
fn function_list() -> String {
    qrp_feature::help()
        .functions
        .iter()
        .map(|f| {
            let args: Vec<String> = f
                .params
                .iter()
                .map(|p| match p.default {
                    Some(default) => format!("{}={default}", p.name),
                    None => p.name.to_owned(),
                })
                .collect();
            format!("{}({})", f.name, args.join(", "))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The operators of the DigScript, for the schema description and the Help.
const OPERATORS: &str = "+ - * /, comparisons < <= > >= == != (not chained), & | ! (choosing by a condition is the function if(condition, then, else); two-value max(a, b) and min(a, b) are functions, e.g. max(x, 0))";

/// The definition of a tool that is not `strategy_check`: the same object, with the grammar
/// left to `strategy_check`'s schema (a client reads every tool's schema with every request,
/// and the grammar is some thousands of characters).
fn definition_schema() -> Value {
    json!({
        "type": "object",
        "description": "A Strategy definition: a `script` and nothing else. The same object as strategy_check's `definition`, whose schema holds the grammar, the fields and the functions.",
        "properties": {
            "script": {"type": "string", "description": "The Strategy as a script (the grammar is in strategy_check's `definition.script`)."},
        },
        "required": ["script"],
        "additionalProperties": false,
    })
}

/// The definition with its grammar, the fields and the functions: `strategy_check`'s.
fn full_definition_schema() -> Value {
    let fields: Vec<&str> = qrp_feature::help().interfaces[0]
        .fields
        .iter()
        .map(|f| f.name)
        .collect();
    json!({
        "type": "object",
        "description": format!(
            "A Strategy definition: a `script` and nothing else (the handbook's chapter 03-strategy, read with handbook_read, explains it) (the number of instruments held is the run's: max_positions of a preview, an operation or a QQL run). Every expression is over the imported alias's fields (e.g. `s.close`; fields: {}) and `$name` parameters. Operators: {OPERATORS}. Functions: {} (meanings and examples: strategy_check with `help: true`). A saved 分析指標 can be called by name in a role expression (`rsi(s, Period=14)`; feature_list).",
            fields.join(", "),
            function_list()
        ),
        "properties": {
            "script": {"type": "string", "description": SCRIPT_GUIDE},
        },
        "required": ["script"],
        "additionalProperties": false,
    })
}

/// The script a Strategy is written in, as the tools describe it (strategy.md §2.2).
const SCRIPT_GUIDE: &str = "The Strategy as a script, one statement per line (a statement goes on while a parenthesis is open). `#` starts a comment to the end of the line (a comment changes nothing). Statements: `$period:14` declares a parameter (`$th:0.6` a Number, `$b:true` a Bool; first), `import primary jquants.equity.daily as s` (exactly one primary import; `import jquants.classification.sector33 as sec` for sector functions), optional `snapshot name = expression` (a market value taken at the decision of a position's first buy, read as `position.snap.name` by exit_held and exit1) and `track name = ...` (read as `position.track.name`), variables `name = expression` (ASCII names; define before use; a variable is used by writing its name in a later expression and means exactly the expression in place, so a variable that reads `position.*` can only be used in exit_held / exit1 arguments), and the calls: `entry(condition, ..., score = expr, threshold = n)` buys when ALL conditions hold (zero conditions allowed); `score` (optional) is a buy score provably within 0..1 (clip(x, 0, 1), a *_score function, rank or group_rank) and then `threshold` (0..1, or `$name` of a Number parameter) is required: instruments at or above it are bought, highest first; without a score all candidates tie and ties buy in code order. `exit(condition, ..., signal = expr, threshold = n)` sells a held instrument in full when ANY argument is true (or when the optional `signal`, a 0..1 score that cannot read `position`, reaches its `threshold`); it is the condition of the market: it cannot read `position`, and it is judged for an instrument that is not held as well, so an instrument whose `exit` holds on the buy day is not bought. `exit_held(condition, ...)` sells a held instrument in full when ANY argument is true and is read only while held (it never stops a buy); its conditions may read `position.bars_held`, `position.entry_price`, `position.first_entry_price`, `position.high_since_entry`, `position.low_since_entry`, `position.close_high_since_entry`, `position.lots`, `position.stage` (0, or 1 after exit1 sold), `position.snap.<name>` and `position.track.<name>`. A held instrument is sold when `exit` or `exit_held` holds. Optional `exit1(condition, ..., ratio = r)`: the first stage of a two-stage Exit (when true and exit is not, `ratio` (0..1, default a half) of the held lots is sold once per position). Optional `select(condition, ...)`: a condition a buy candidate must also hold, evaluated after the entry and before the ranking and the slots (about money and slots, e.g. a price cap; the instrument screen does not apply it). Exactly one `entry`, and one `exit` or one `exit_held` (or both). Example: `import primary jquants.equity.daily as s` / `liquid = rolling_mean(s.turnover, 20) > 1e8` / `stop = s.close < position.entry_price * 0.9` / `entry(liquid, s.close > rolling_max(s.close, 250), score = rank(s.market_cap), threshold = 0.5)` / `exit_held(stop, position.bars_held >= 20)`.";

fn list_schema() -> Value {
    object(
        json!({
            "strategy_id": {"type": "string", "description": "Only this Strategy (every version)."},
            "version": {"type": "integer", "minimum": 1, "description": "With `strategy_id`: only this version."},
            "brief": {"type": "boolean", "description": "true leaves the scripts out (ids, names and descriptions stay); false gives them. Default: true without `strategy_id`, false with it."},
        }),
        &[],
    )
}

fn none_schema() -> Value {
    object(json!({}), &[])
}

fn diff_schema() -> Value {
    object(
        json!({
            "definition": definition_schema(),
            "strategy_id": {"type": "string", "description": "The saved Strategy to compare with."},
            "version": {"type": "integer", "minimum": 1, "description": "The version to compare with; omit for the latest shown one."},
        }),
        &["definition", "strategy_id"],
    )
}

fn check_schema() -> Value {
    object(
        json!({
            "definition": full_definition_schema(),
            "help": {"type": "boolean", "description": "true adds the DigScript reference (`help`) to the result; with no definition, only the reference is returned."},
        }),
        &[],
    )
}

/// The aliases the screen's Help uses in Strategy examples (`DslEditor.tsx`).
fn strategy_alias(interface_id: &str) -> &'static str {
    match interface_id {
        "equity_bar" => "s",
        "sector33" => "sec",
        "usdjpy" => "fx",
        _ => "x",
    }
}

/// A Help example written for a Feature (`c` the bars, `s` the sector) as the Strategy
/// screen shows it (`s` the bars, `sec` the sector): `strategyExample` of `DslEditor.tsx`.
fn strategy_example(example: &str) -> String {
    let mut out = String::with_capacity(example.len() + 8);
    let chars: Vec<char> = example.chars().collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut k = 0;
    while k < chars.len() {
        if !word(chars[k]) {
            out.push(chars[k]);
            k += 1;
            continue;
        }
        let start = k;
        while k < chars.len() && word(chars[k]) {
            k += 1;
        }
        let token: String = chars[start..k].iter().collect();
        let dot = chars.get(k) == Some(&'.');
        out.push_str(match token.as_str() {
            "s" if !dot => "sec",
            "c" if dot => "s",
            other => other,
        });
    }
    out
}

/// How a saved Feature is called (docs/spec/dsl.md §9), for `feature_list` and the DigScript reference.
const CALL_SYNTAX: &str = "name(alias, ..., Param=value, ...) or name@N(...): a saved Feature (feature_list) is replaced by its formula before the run. The inputs come first, by the caller's own aliases (`s`), in the order of the Feature's `input` lines; the primary input must be given the primary (`s`). Parameters follow by name, spelled as the Feature declares them (`Period=14`; a number, a boolean or a `$param` of the same kind; left out = the Feature's saved default). Without `@N` the latest shown version is read. A Feature may call another. Not in `snapshot` / `track` lines.";

/// The DigScript reference for `strategy_check` with `help: true`: the screen's Help (one table
/// of interfaces and functions, `qrp_feature::help`) in the Strategy's words.
fn dsl_help() -> Value {
    let help = qrp_feature::help();
    json!({
        "imports": help.interfaces.iter().map(|i| {
            let alias = strategy_alias(i.interface_id);
            let primary = if i.interface_id == "equity_bar" { "primary " } else { "" };
            json!({
                "import": format!("import {primary}{} as {alias}", i.asset_id),
                "label": i.label,
                "fields": i.fields.iter().map(|f| json!({
                    "name": format!("{alias}.{}", f.name), "label": f.label, "unit": f.unit,
                })).collect::<Vec<_>>(),
            })
        }).collect::<Vec<_>>(),
        "operators": OPERATORS,
        "feature_calls": CALL_SYNTAX,
        "script": SCRIPT_GUIDE,
        "script_reference": crate::features::script_help(),
        "operator_table": help.operators,
        "unknown_reasons": help.reasons,
        "notes": "Windows count observations (market days with a row), not calendar days; a window not yet full is unknown, and an unknown Entry does not buy. adj_* prices (AdjustedPrice) only work in ratios such as pct_change: they cannot be a role's output, be compared with or added to a non-zero constant, or be the value of a cross-instrument function (rank, group_rank, sum, count, mean, group_*). start= takes an observation day at 00:00Z, e.g. start=\"2024-01-04T00:00:00Z\".",
        "functions": help.functions.iter().map(|f| {
            let args: Vec<String> = f.params.iter().map(|p| match p.default {
                Some(default) => format!("{}={default}", p.name),
                None => p.name.to_owned(),
            }).collect();
            json!({
                "signature": format!("{}({})", f.name, args.join(", ")),
                "summary": f.summary,
                "example": strategy_example(f.example),
            })
        }).collect::<Vec<_>>(),
    })
}

fn parameters_schema(description: &str) -> Value {
    json!({
        "type": "object",
        "description": description,
        "additionalProperties": {"type": ["number", "boolean"]},
    })
}

fn preview_schema() -> Value {
    object(
        json!({
            "strategy_id": {"type": "string", "description": "A saved Strategy (with version); not with definition."},
            "version": {"type": "integer", "minimum": 1},
            "definition": definition_schema(),
            "parameters": parameters_schema("Every declared parameter by name, without `$`. An Int takes an integer, a Number a number (write 1.0 for a whole Number), a Bool a boolean. Not with parameter_sets."),
            "parameter_sets": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_PARAMETER_SETS,
                "items": parameters_schema("One run's parameters, as `parameters`."),
                "description": "Runs one Preview per set, in order, with the same conditions (at most 20).",
            },
            "from": {"type": "string", "description": "First observation day, YYYY-MM-DD."},
            "to": {"type": "string", "description": "Last observation day, YYYY-MM-DD."},
            "initial_cash": {"type": ["number", "string"], "description": "Yen."},
            "commission_rate": {"type": "number", "description": "Rate of the traded value per fill, e.g. 0.001. 0 must be given explicitly. Only the provider RATE uses it; the others ignore it (their own table is charged)."},
            "provider": {"type": "string", "enum": ["RATE", "TACHIBANA", "IB_FIXED", "MOOMOO", "KABU_SOR", "KABU_NO_SOR"], "description": "The broker's commission: RATE (default) = commission_rate of the traded value; TACHIBANA = 立花証券 e支店 individual course (by each order's value: 77 yen up to 100,000 … 1,100 above 10 million, tax included); IB_FIXED = Interactive Brokers 0.088% (min 88 yen); MOOMOO = 0 yen; KABU_SOR = kabuステーション with the SOR order, 0 yen; KABU_NO_SOR = kabuステーション without the SOR (by each order's value: 55 yen up to 50,000 … 535 up to 1,000,000, then 0.099% + 99 yen, at most 4,059, tax included). The quantity is decided with the commission held with the lots (the handbook's chapter 06-backtest, read with handbook_read, tells how the cost is counted)."},
            "slippage_bps": {"type": "number", "description": "Basis points, e.g. 5. 0 must be given explicitly."},
            "minimum_purchasable_lots": {"type": "integer", "minimum": 1, "description": "A buy is at least this many lots (the run's, not the Strategy's). Required: it decides the result, so the call names it; strategy_list `settings` shows the data settings' value, which is only what the screen offers as the first value of its field."},
            "target_gross_budget_jpy": {"type": "integer", "minimum": 1, "description": "The budget of a buy in yen: an instrument whose lots cost more is not a candidate. Required (it decides the result), like minimum_purchasable_lots; give the fixed budget even when budget_follows_cash is true. strategy_list `settings` shows the data settings' value to copy."},
            "budget_follows_cash": {"type": "boolean", "description": "true: the budget follows the Strategy's cash (no price cap; target_gross_budget_jpy is then only the fixed budget the record keeps); false: target_gross_budget_jpy caps the price. Required."},
            "max_positions": {"type": ["integer", "null"], "minimum": 1, "description": "At most this many instruments held (the run's, not the Strategy's). Required: it decides the result, so the call names it; null buys the most lots of each buy in order from the cash left (no limit). With it, a day buys new instruments only up to the free slots: N − (the holdings on the decision day − the holdings sold in full that day); a half sale frees none, and a held instrument gets no further buy. The cash of the decision day (the proceeds of that day's sells are not counted) is split evenly over the largest number k (up to the free slots) of candidates that can each afford one lot (単元, the share-trading unit; not an FX lot) at that share; a candidate that cannot is not bought (ALLOCATION_SHARE_INSUFFICIENT), and the rest buy one more lot each in score order while they can. How many lots fit is counted at the upper price limit (the next day's limit-up from the decision day's close) × the lot × (1 + commission), what the broker holds back for a market buy; the buy at the actual open price is the smaller of that count and what the cash left then buys, and no other instrument is picked instead, so the amount bought is often below the share of the cash."},
        }),
        &[
            "from",
            "to",
            "initial_cash",
            "commission_rate",
            "slippage_bps",
            "minimum_purchasable_lots",
            "target_gross_budget_jpy",
            "budget_follows_cash",
            "max_positions",
        ],
    )
}

fn details_schema() -> Value {
    object(
        json!({
            "preview_id": {"type": "string"},
            "kind": {"type": "string", "enum": ["trades", "orders", "volume_limits", "holdings", "contributions", "instruments", "decisions"]},
            "page": {"type": "integer", "minimum": 0, "description": "0-based; default 0."},
            "from": {"type": "string", "description": "YYYY-MM-DD, inclusive."},
            "to": {"type": "string", "description": "YYYY-MM-DD, inclusive."},
            "instrument_id": {"type": "string"},
            "status": {"type": "string", "description": "orders only: FILLED, REJECTED, UNFILLED or CANCELLED."},
            "outcome": {"type": "string", "description": "decisions only: an outcome code such as CANDIDATE or EXIT_SELL."},
        }),
        &["preview_id", "kind"],
    )
}

fn qql_schema() -> Value {
    object(
        json!({
            "query": {
                "type": "object",
                "description": "A search: {\"kind\": \"search\", \"period\": {\"from\": \"YYYY-MM-DD\", \"to\": \"YYYY-MM-DD\"}, \"universe\"?: \"all\"|\"in_budget\", \"codes\"?: [code], \"dates\"?: [date], \"inputs\"?: \"input primary s: equity_bar\", \"let\"?: {name: DigScript}, \"where\"?: DigScript condition, \"measure\"?: {name: \"fwd_return(20)\"}, \"group_by\"?: [key], \"agg\"?: {name: aggregation}, \"having\"?: condition over the agg columns, \"order_by\"?: [\"col desc\"], \"limit\"?: 200}. Example (IC and quintiles of nearness to the 52-week high): {\"kind\": \"search\", \"period\": {\"from\": \"2022-11-02\", \"to\": \"2026-09-24\"}, \"let\": {\"near\": \"s.adj_close / rolling_max(s.adj_close, 250) - 1\"}, \"measure\": {\"xr\": \"fwd_excess(20)\"}, \"group_by\": [\"bucket(near, 5)\"], \"agg\": {\"q\": \"daily_mean(xr)\", \"ic\": \"rank_corr(near, xr)\", \"n\": \"count()\"}}. Also in a search: `measure` may use mkt_return(h), mkt_capw_return(h) (cap-weighted, in place of TOPIX), budget_return(h), budget_capw_return(h) (the in-budget universe; needs Settings) = the benchmark index from the next session's open (where `fwd_return` starts and a buy fills; the overnight from the decision day's close is taken out) to the close h sessions later, and exit_return(e) = the return of one holding bought at the next open and sold by the exit e of \"exits\": {e: {\"declarations\"?, \"exit\": DigScript (the market's; may be left out when \"exit_held\" is given), \"exit_held\"?: DigScript (read only while held; may read `position`), \"exit1\"?: DigScript, \"horizon\": 2..250, \"lots\"?: 2, \"commission_rate\"?: 0, \"slippage_bps\"?: 0}} (the Strategy's Exit/exit1 rules, or instead of declarations/exit/exit_held/exit1 a saved Strategy: \"strategy\": {\"id\", \"version\"} reads its declarations, Exit and exit1; one with exit_signal, an exit1_ratio other than a half or stages after the first (exit2..exit4) is refused; so is a condition no stage can meet, written or in the Strategy (`position.stage` of 2 or more; 1 or more in exit1 or in an exit without exit1: the position is at stage 0 or 1, exit1 is judged at 0). A branch that cannot be taken only because of the horizon (`position.bars_held` past horizon-2), the lots (a split or consolidation could change them) or the single buy (`position.entry_price` vs `position.first_entry_price`) is told, with how many positions had a `position.snap.<name>` unknown on the decision day, in the answer's top-level `exit_notes` array ([{exit, kind, role?, condition?, message}]; values unchanged; absent when there is nothing to tell); unknown when not sold by the horizon — `exit_state(e)` gives the reason per row as a code to take shares of, e.g. `mean(st == 3)`: 0 sold, 1 no open price on the fill session, 2 no session after the decision day, 3 the data ends before the horizon, 4 not sold by a horizon the data covers; `exit_peak(e)` / `exit_trough(e)` give the highest high / lowest low of the held position over its fill price minus 1, until the sale, unknown where the return is; the costs as the Preview charges them, none unless given, also on the sample_matched rows); `agg` also has known(x), win(x) (the share above 0), and with \"sample_matched\": {\"pool\"?: DigScript condition, \"seeds\"?: 20, \"seed\"?: 0, \"by\"?: [up to 2 keys: regime(..), bucket(x, k), sector(g)]} the same-day random baseline matched(a), matched_sd(a), matched_quantile(a, p), pool(a), daily_excess(x) (group_by only by year, month, date or a market regime; with `by` the draw takes, per stratum of the day's universe, as many pool rows as the day has rows in it, and group_by \"stratum(1)\" / \"stratum(2)\" (the values of the `by` keys) lines the real rows up with the random ones stratum by stratum; `by` cannot be used with pool / daily_excess); \"tables\": [{\"name\", \"group_by\"?, \"agg\", \"having\"?, \"order_by\"?, \"limit\"?}] (up to 32) aggregates the same rows in the same one evaluation more ways and comes back as `tables`. Templates expand to one search, returned as `expanded` (edit it and send it back as a search): {\"kind\": \"feature\", \"period\", \"features\": {name: DigScript} (1..20), \"screen\"?: DigScript condition, \"horizon\"?: 20, \"buckets\"?: 5, \"by\"?: [group_by key]} returns per feature the IC (ic_<f>) and its t (t_<f>) against fwd_excess(horizon), overall and per `by` key, and the quantile means (q_<f>); {\"kind\": \"condition\", \"period\", \"condition\": DigScript condition, \"screen\"?, \"exits\"? and/or \"horizons\"?: [h], \"seeds\"?, \"seed\"?, \"pool\"?: false, \"by\"?} returns per measured column the count, mean, daily mean, median, win rate and t, beside the same-day random rows of the screen (m_random, m_random_sd, m_random_p05/p95; with `entry_risk: true` and horizons also lo<h> (fwd_min_return), lc<h> (fwd_min_vs_close) and gap (open_gap) columns; with pool: true also the whole screen's mean and the excess, which is heavy). Both templates also take universe, inputs and let. An account over windows: {\"kind\": \"portfolio\", \"strategy\": {\"id\", \"version\"} or {\"definition\": {...}}, \"parameters\": {name: value} (every declared parameter), \"period\", \"windows\": {\"sessions\": n, \"step_sessions\"?: s} (null = the whole period), \"initial_cash\": amount, \"settings\": {\"target_gross_budget_jpy\", \"minimum_purchasable_lots\"} (required; or {\"budget_follows_cash\": true, \"minimum_purchasable_lots\"}, or every run's own in a vary patch), \"commission_rate\", \"slippage_bps\" (both required), \"compare\"?: false, \"deflate\"?: false, \"split\"?: {\"at\": \"YYYY-MM-DD\"}, \"vary\"?: [{\"name\", \"parameter\", \"values\": [...]} or {\"name\", \"patches\": {label: {\"script\"?, \"set\"?: {variable: expression}, \"entry_add\"?: [condition], \"entry_drop\"?: [name], \"exit_add\"?: [condition], \"exit_drop\"?: [name], \"exit_held_add\"?: [condition], \"exit_held_drop\"?: [name], \"select_add\"?, \"exit1_ratio\"?, \"max_positions\"?, \"max_position_ratio\"?, \"minimum_purchasable_lots\"?, \"parameters\"?, \"initial_cash\"?, \"settings\"?}}}], \"average\"?: [axis], \"baseline\"?: {axis: label}, \"by\"?: [\"part\", \"start_year\"], \"select\"?: [metric path, or runs, rows, split, deflated, *]} (see the description above). An instruments run: {\"kind\": \"instruments\", \"strategy\", \"parameters\", \"period\", \"commission_rate\", \"slippage_bps\" (both required), \"top\"?: 10, \"provider\"?, \"withholding_tax\"?, \"grade\"?: false, \"variants\"?: {name: patch}, \"baseline\"?: name, \"trade_list\"?: {\"limit\"?, \"offset\"?, \"order_by\"?, \"exit_terms\"?, \"columns\"?}, \"trade_stats\"?: {\"columns\"?, \"group_by\"?, \"agg\", \"order_by\"?, \"limit\"?}} (see the description above; strategy may be {\"definition\": {...}}). An account run (several runs side by side on one account's cash): {\"kind\": \"account\", \"cash\": yen, \"share\": \"fixed\"|\"pool\", \"operations\": [{\"name\", \"priority\": integer (smaller first when the cash is short), \"portfolio\": a portfolio query of one run without windows, all of one period}]} (fixed: each buys within its own initial_cash and what it made; pool: only the account's cash limits the BUYs. SELLs are always sent and fund the same morning's BUYs; a BUY left out is not bought later while its own run goes on as if it had been. The answer has per operation `alone` and `in_account` (final_equity, total_return, max_drawdown), `left_out` by note, and for the account its return, drawdown, cash share, the largest share of one instrument and the days two operations held the same instrument. When the cash covers every initial_cash and share is fixed nothing is left out)."
            },
            "explain": {"type": "boolean", "description": "A portfolio query: the plan (runs, windows, nodes evaluated, the runs the data would refuse) instead of the result, without running or recording anything."},
        }),
        &["query"],
    )
}

fn window_schema() -> Value {
    object(
        json!({
            "run_id": {"type": "string", "description": "The saved result (qql_run's `run_id`) of a portfolio query."},
            "run": {"type": "integer", "minimum": 0, "description": "The index in the result's `runs` (every combination of the axes of `vary`, the last axis the fastest)."},
            "window": {"type": "integer", "minimum": 0, "description": "The index in the result's `rows` (the window's order, from 0)."},
        }),
        &["run_id", "run", "window"],
    )
}

fn results_schema() -> Value {
    object(
        json!({
            "run_id": {"type": "string", "description": "A run (qql_run's `run_id`, or one of the list): its entry with the query."},
            "kind": {"type": "string", "description": "Only the runs of this kind of query."},
            "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "The most runs to list (default 20)."},
            "before": {"type": "string", "description": "Only the runs before this time (`at` of a listed run)."},
        }),
        &[],
    )
}

fn cancel_schema() -> Value {
    object(
        json!({
            "job": {"type": "integer", "minimum": 1, "description": "The sweep to stop (`job` of the list without it); omit to list the sweeps going now."},
            "finish": {"type": "boolean", "description": "true (with `job`, a sweep with `narrow`): add no more stages and answer with what is done, instead of stopping without a result."},
        }),
        &[],
    )
}

fn sweep_schema() -> Value {
    object(
        json!({
            "action": {"type": "string", "enum": ["start", "status", "rows", "cancel", "resume", "delete"], "description": "What to do (see the tool's description)."},
            "query": {"type": "object", "description": "With `start`: the `fx_trial_vary` query, as qql_run takes it (a grid of `vary` `values`)."},
            "sweep": {"type": "string", "description": "The sweep (`sweep` of start's answer): with `status` (omit to list all), `rows`, `cancel`, `resume`, `delete`."},
            "offset": {"type": "integer", "minimum": 0, "description": "With `rows`: the first row of the page (default 0)."},
            "limit": {"type": "integer", "minimum": 1, "maximum": 200, "description": "With `rows`: the most rows in the page (default 20)."},
            "order_by": {"type": "string", "description": "With `rows`: `<column>` or `<column> desc`, a column of the answer's `columns` (default: the order of the runs)."},
        }),
        &["action"],
    )
}

fn examples_schema() -> Value {
    object(
        json!({
            "kind": {"type": "string", "enum": EXAMPLE_KINDS, "description": "Only the examples of this kind, with its `reference` (the kind's whole grammar); omit for all the examples."},
            "skill": {"type": "string", "enum": crate::mcp_skills::names(), "description": "Instead of the examples, the text of this server's skill of that name (the same SKILL.md a client that loads skills reads). Not with `kind`."},
        }),
        &[],
    )
}

fn handbook_search_schema() -> Value {
    object(
        json!({
            "query": {"type": "string", "description": "A few words to look for, separated by spaces (e.g. `Strategy 保存`, `スリッページ`, `取得 失敗`)."},
            "limit": {"type": "integer", "minimum": 1, "maximum": 20, "description": "The most sections to return (default 8)."},
        }),
        &["query"],
    )
}

fn handbook_read_schema() -> Value {
    object(
        json!({
            "chapter": {"type": "string", "enum": crate::mcp_handbook::chapter_names(), "description": "The chapter; omit for the list of chapters."},
            "section": {"type": "string", "description": "A section of the chapter by its heading; omit for the chapter's sections (and its text when short)."},
        }),
        &[],
    )
}

fn chart_schema() -> Value {
    object(
        json!({
            "run_id": {"type": "string", "description": "The run (qql_run's `run_id`)."},
            "chart": {"type": "string", "description": "The chart's id (from the list without `chart`), e.g. `distribution`, `equity:0` or `main:q`; omit to list the run's charts."},
        }),
        &["run_id"],
    )
}

/// The kinds of query `qql_examples` has examples of.
const EXAMPLE_KINDS: [&str; 9] = [
    "search",
    "feature",
    "condition",
    "instruments",
    "portfolio",
    "fx_search",
    "fx_trial",
    "fx_trial_pairs",
    "fx_trial_vary",
];

/// The worked queries of `qql_examples` (every one compiles: the test below), with the
/// examples of `kind` only when it is given.
pub(crate) fn qql_examples(kind: Option<&str>) -> Value {
    let mut examples: Value =
        serde_json::from_str(include_str!("qql_examples.json")).expect("qql_examples.json");
    if let Some(kind) = kind {
        examples["examples"]
            .as_array_mut()
            .expect("examples")
            .retain(|e| e["kind"] == kind);
        if kind != "portfolio" {
            examples
                .as_object_mut()
                .expect("examples")
                .remove("exit_values");
        }
        if !kind.starts_with("fx_") {
            examples
                .as_object_mut()
                .expect("examples")
                .remove("fx_notes");
        }
        if let Some(reference) = crate::qql_reference::of(kind) {
            examples["reference"] = json!(reference);
        }
    }
    examples
}

/// The days of period an example keeps at least after its history floor; with less data the
/// example begins at the data's first day and says what is short (`placed`), and it is refused
/// for its history (the refusal says the first day that works, `earliest_from`).
const EXAMPLE_PERIOD_LEAST_DAYS: i32 = 60;
/// Sessions a calendar day holds, at the least (about 245 a year is 0.67), and the days a first
/// window may lose by beginning at the first session of a month: what a `windows.sessions` is
/// shortened to fit the period by.
const SESSIONS_PER_DAY_LEAST: f64 = 0.64;
const WINDOW_START_SLACK_DAYS: i32 = 31;
const WINDOW_SESSIONS_LEAST: u64 = 20;
/// Sessions of a month (245 a year): `windows.sessions` told in months.
const SESSIONS_PER_MONTH: f64 = 245.0 / 12.0;

/// Moves each example's `period` by whole days so that it ends at the data's last day, and
/// begins no earlier than the data's first day plus the example's `history_days` (the days of
/// data its expressions read before the period; `DSL_INSUFFICIENT_HISTORY` otherwise). What
/// is tied to the period moves with it, so that an example copied as it is runs on the data at
/// hand: `split.at` keeps its place in the period, a `start="YYYY-MM-DD"` written in an
/// expression moves by the same days (not before the first day), and a `windows.sessions` the
/// period cannot hold is shortened to what it holds. An example that still cannot run on this
/// data says why in `placed`. The currency examples (`from` / `to` of the bars) are left:
/// their range is the bars', which this context does not tell. Adds `data` and says so in
/// `rules`.
fn place_examples(examples: &mut Value, context: &Value) {
    let day = |value: &Value| value.as_str().and_then(qrp_data::Date::parse);
    let (Some(first), Some(last)) = (day(&context["first"]), day(&context["last"])) else {
        return;
    };
    for example in examples["examples"].as_array_mut().into_iter().flatten() {
        let history = example["history_days"].as_i64().unwrap_or(0) as i32;
        let mut notes = Vec::new();
        let query = &mut example["query"];
        let (Some(to), Some(from)) = (day(&query["period"]["to"]), day(&query["period"]["from"]))
        else {
            continue;
        };
        let by = last.0 - to.0;
        let mut floor = first.0 + history;
        if floor > last.0 - EXAMPLE_PERIOD_LEAST_DAYS {
            notes.push(format!(
                "reads {history} days of data before its period; the data has {} days, so it is refused with DSL_INSUFFICIENT_HISTORY (the refusal gives `earliest_from`): it needs more data",
                last.0 - first.0
            ));
            floor = first.0;
        }
        let new_from = (from.0 + by).max(floor);
        query["period"]["from"] = json!(qrp_data::Date(new_from).to_string());
        query["period"]["to"] = json!(last.to_string());
        // Where `split.at` stood in the period stays.
        if let Some(at) = day(&query["split"]["at"]) {
            let (old, new) = (
                i64::from(to.0 - from.0).max(1),
                i64::from(last.0 - new_from),
            );
            let place = i64::from(at.0 - from.0) * new / old;
            query["split"]["at"] = json!(qrp_data::Date(new_from + place as i32).to_string());
        }
        // A window the period cannot hold is shortened to what it holds.
        let mut shortened_windows = None;
        if let Some(sessions) = query["windows"]["sessions"].as_u64() {
            let days = (last.0 - new_from - WINDOW_START_SLACK_DAYS).max(0);
            let fits = (f64::from(days) * SESSIONS_PER_DAY_LEAST) as u64;
            if fits < sessions {
                let shortened = fits.max(WINDOW_SESSIONS_LEAST);
                query["windows"]["sessions"] = json!(shortened);
                notes.push(format!(
                    "windows.sessions shortened from {sessions} to {shortened}, what the period of this data holds"
                ));
                shortened_windows = Some((sessions, shortened));
            }
        }
        move_starts(query, by, first.0);
        let has_windows = !query["windows"].is_null();
        let written_days = to.0 - from.0;
        let placed_days = last.0 - new_from;
        // The words of the example follow what was placed: a window of 245 sessions is "one
        // year", 183 is not.
        if let Some((written, now)) = shortened_windows {
            let months = ((now as f64) / SESSIONS_PER_MONTH).round().max(1.0) as u64;
            let say = |example: &mut Value, key: &str, from: &str, to: String| {
                if let Some(text) = example[key].as_str().filter(|t| t.contains(from)) {
                    example[key] = json!(text.replace(from, &to));
                }
            };
            say(
                example,
                "purpose",
                "1-year windows",
                format!(
                    "windows of {now} sessions (about {months} months; {written}, one year, does not fit this data)"
                ),
            );
            say(
                example,
                "read",
                &format!("{written} is about one year"),
                format!(
                    "here {now} is about {months} months ({written}, about one year, does not fit this data)"
                ),
            );
        }
        if has_windows && placed_days < written_days {
            notes.push(format!(
                "the period is {placed_days} days, shorter than the {written_days} days of the example as written; the counts its `read` gives (windows, runs) are of the period as written"
            ));
        }
        if !notes.is_empty() {
            example["placed"] = json!(notes.join("; "));
        }
    }
    examples["data"] = json!({"first": context["first"], "last": context["last"]});
    if let Some(rules) = examples["rules"].as_str() {
        examples["rules"] = json!(format!(
            "{rules} Here the examples are already placed on this data: periods end at `data.last` and begin no earlier than `data.first` plus the example's `history_days` (the days its expressions read before the period; with less data the refusal is DSL_INSUFFICIENT_HISTORY, whose error gives `earliest_from`, the first day that works), `split.at` and `start=\"…\"` dates move with the period, and a `windows.sessions` the period cannot hold is shortened. An example that this data cannot run says why in `placed`. The currency examples' `from` / `to` are not moved."
        ));
    }
}

const JST_MS: i64 = 9 * 3_600_000;
const DAY_MS: i64 = 86_400_000;

/// The pairs a currency example names: its `asset` / `assets`, and the `asset = …` of a
/// `market(fx, …)` in the script of a Strategy it carries (`fx_trial_of_a_script`).
fn fx_pairs_named(query: &Value) -> Vec<&'static str> {
    let mut assets: Vec<&str> = Vec::new();
    assets.extend(query["asset"].as_str());
    assets.extend(
        query["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    if let Some(script) = query["strategy"]["definition"]["script"].as_str() {
        let mut rest = script;
        while let Some(at) = rest.find("asset") {
            rest = &rest[at + "asset".len()..];
            if let Some(value) = rest.trim_start().strip_prefix('=') {
                let value = value.trim_start();
                let end = value
                    .find(|c: char| c == ',' || c == ')' || c.is_whitespace())
                    .unwrap_or(value.len());
                assets.push(&value[..end]);
            }
        }
    }
    let mut pairs: Vec<&'static str> = Vec::new();
    for asset in assets {
        if let Some(pair) = qrp_qql::fx::pair_of(asset)
            && !pairs.contains(&pair)
        {
            pairs.push(pair);
        }
    }
    pairs
}

/// The kinds of currency query the synthetic demo runs (`qql.rs`: `fx_trial` and `fx_trial_vary`
/// are not kept anywhere; the rest are refused with `DEMO_ACTIVE`).
const DEMO_FX_KINDS: [&str; 2] = ["fx_trial", "fx_trial_vary"];
/// The examples whose 200-bar average does not fit the days of the demo on 4-hour bars.
const DEMO_FINER_FRAME: [&str; 2] = ["fx_trial_rsi_pullback", "fx_trial_vary_grid"];

/// While the synthetic demo is on: moves the `from` / `to` of each currency example the demo
/// runs (`fx_trial` and `fx_trial_vary`) onto the days its pairs hold bars, so that an example
/// copied as it is has bars to run on. `pairs` is `GET /api/fx/pairs` (each pair's `held`
/// first and last day bar; `taking_in` while the demo takes its history in) and `today` the
/// Japan-time date. A pair the demo makes holds the last [`HISTORY_DAYS`](crate::demo_synth)
/// days up to today once its history is in: while it is still being taken in (or nothing is in
/// yet) the example is placed on those days, not on what is in so far, and `placed` says that a
/// run waits (`FX_HISTORY_STARTING`) until it ends. The period ends the day after the last day
/// and keeps its length, but begins no earlier than the first day all the pairs it names hold
/// bars of (the demo holds 31 days, the examples are written over years of a real pair). A pair
/// the demo does not make is said in `placed`; with none of its pairs holding bars an example
/// stays as written, and says so; the kinds the demo does not run are left as written and say
/// so. An example whose average needs more bars than the period holds at its frame
/// (`fx_trial_rsi_pullback`'s 200-bar average on 4-hour bars: 181 in 31 days, so every entry is
/// unknown and there is no trade) is placed on 1-hour bars, and says so. Adds `fx_data` and
/// says so in `rules`.
pub(crate) fn place_fx_examples(examples: &mut Value, pairs: &Value, today: qrp_data::Date) {
    let held = fx_pairs_of(pairs);
    let day = |value: &Value| value.as_str().and_then(qrp_data::Date::parse);
    let rows: Vec<(&str, qrp_data::Date, qrp_data::Date)> = held
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some((
                row["pair"].as_str()?,
                day(&row["first_day"])?,
                day(&row["last_day"])?,
            ))
        })
        .collect();
    let taking_in: Vec<&str> = pairs["pairs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["taking_in"] == true)
        .filter_map(|row| row["pair"].as_str())
        .collect();
    // The days a pair holds, or will hold: (first, last, whether the history is still coming).
    let days_of = |pair: &str| -> Option<(i32, i32, bool)> {
        let row = rows.iter().find(|(held, ..)| *held == pair);
        let coming = taking_in.contains(&pair) || row.is_none();
        if crate::demo_synth::PAIRS.contains(&pair) && coming {
            let days = crate::demo_synth::HISTORY_DAYS as i32;
            return Some((today.0 - days, today.0, true));
        }
        row.map(|(_, first, last)| (first.0, last.0, false))
    };
    for example in examples["examples"].as_array_mut().into_iter().flatten() {
        let name = example["name"].as_str().unwrap_or_default().to_owned();
        let query = &mut example["query"];
        let Some(kind) = query["kind"]
            .as_str()
            .filter(|kind| kind.starts_with("fx_"))
        else {
            continue;
        };
        // The demo runs only these (qql.rs: the other kinds are refused with DEMO_ACTIVE):
        // the others are left as written, for real data, and say so.
        if !DEMO_FX_KINDS.contains(&kind) {
            example["placed"] = json!(format!(
                "{kind} does not run while the synthetic demo is on (DEMO_ACTIVE; only {} do): its period is left as written, for real data",
                DEMO_FX_KINDS.join(" and ")
            ));
            continue;
        }
        let (Some(from), Some(to)) = (day(&query["from"]), day(&query["to"])) else {
            continue;
        };
        let named = fx_pairs_named(query);
        let (with, without): (Vec<&str>, Vec<&str>) =
            named.iter().partition(|pair| days_of(pair).is_some());
        let spans: Vec<(i32, i32, bool)> = with.iter().filter_map(|p| days_of(p)).collect();
        let first = spans.iter().map(|span| span.0).max();
        let last = spans.iter().map(|span| span.1).min();
        let mut notes = Vec::new();
        if !without.is_empty() {
            notes.push(format!(
                "{} holds no bar in this data: its row has no trade (the answer's `fx_data.note` says so)",
                without.join(", ")
            ));
        }
        match (first, last) {
            (Some(first), Some(last)) if first <= last => {
                // The period ends before `to` (00:00 Japan time): the day after the last day.
                let new_to = last + 1;
                let new_from = (new_to - (to.0 - from.0)).max(first);
                query["from"] = json!(qrp_data::Date(new_from).to_string());
                query["to"] = json!(qrp_data::Date(new_to).to_string());
                let days = i64::from(new_to - new_from);
                if days < i64::from(to.0 - from.0) {
                    notes.push(format!(
                        "the period is {days} days, the days these pairs hold bars of, shorter than the {} days of the example as written",
                        to.0 - from.0
                    ));
                }
                if spans.iter().any(|span| span.2) {
                    notes.push(
                        format!(
                            "the demo is still taking its history in. A run now is answered FX_HISTORY_STARTING (503). {} / デモの履歴を取り込み中です。今流すと FX_HISTORY_STARTING（503）になります。{}",
                            crate::public_demo::not_ready_en(crate::public_demo::STARTING_RETRY_S),
                            crate::public_demo::not_ready_ja(crate::public_demo::STARTING_RETRY_S),
                        ),
                    );
                }
                // A rule whose average is longer than the bars of the period at its frame
                // never has a value: no entry, no trade, and nothing in the answer says why.
                if DEMO_FINER_FRAME.contains(&name.as_str())
                    && query["frame"] == "h4"
                    && days * 6 < 200
                {
                    query["frame"] = json!("h1");
                    if let Some(purpose) = example["purpose"].as_str() {
                        example["purpose"] = json!(purpose.replace("4-hour bars", "1-hour bars"));
                    }
                    notes.push(format!(
                        "frame h1 instead of h4: {days} days hold about {} 4-hour bars, fewer than the 200 its average needs, so no entry would ever be known and there would be no trade",
                        days * 6
                    ));
                }
            }
            (Some(..), Some(..)) => notes.push(
                "the pairs it names hold bars on no day in common: left as written".to_owned(),
            ),
            _ => notes.push("no pair it names holds a bar: left as written".to_owned()),
        }
        if !notes.is_empty() {
            example["placed"] = json!(notes.join("; "));
        }
    }
    examples["fx_data"] = held.clone();
    const NOT_MOVED: &str = "The currency examples' `from` / `to` are not moved.";
    const MOVED: &str = "The currency examples' `from` / `to` are placed on the days the pairs hold bars (`fx_data`: first_day and last_day, Japan time), or will hold once the demo's history is in: the period ends the day after the last day and begins no earlier than the first, so it is shorter than the example as written. Only fx_trial and fx_trial_vary run while the demo is on: the other currency examples are left as written and say so in `placed`; an example whose pair holds no bar says so too.";
    if let Some(rules) = examples["rules"].as_str() {
        examples["rules"] = json!(if rules.contains(NOT_MOVED) {
            rules.replace(NOT_MOVED, MOVED)
        } else {
            format!("{rules} {MOVED}")
        });
    }
}

/// Moves every `start="YYYY-MM-DD"` written in a string of `value` by `by` days, not before
/// `first` (the data's first day).
fn move_starts(value: &mut Value, by: i32, first: i32) {
    match value {
        Value::String(text) => {
            const KEY: &str = "start=\"";
            let mut out = String::with_capacity(text.len());
            let mut rest = text.as_str();
            while let Some(at) = rest.find(KEY) {
                let (head, tail) = rest.split_at(at + KEY.len());
                out.push_str(head);
                match tail.get(..10).and_then(qrp_data::Date::parse) {
                    Some(date) => {
                        out.push_str(&qrp_data::Date((date.0 + by).max(first)).to_string());
                        rest = &tail[10..];
                    }
                    None => rest = tail,
                }
            }
            out.push_str(rest);
            *text = out;
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| move_starts(item, by, first)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| move_starts(item, by, first)),
        _ => {}
    }
}

pub(crate) fn save_schema() -> Value {
    object(
        json!({
            "definition": definition_schema(),
            "name": {"type": "string", "description": "The Strategy's name, one line (shown in the Strategy screen's list and in strategy_list)."},
            "description": {"type": "string", "description": "What the version does and why (may be empty), e.g. the explored period, conditions and result."},
            "replaces": {"type": "integer", "minimum": 1, "description": "With `strategy_id`: overwrite. The version the edit started from (the latest one); it is left out of the change history (hidden, not removed) and the new version takes its place. Refused (STRATEGY_CHANGED) when a later version was saved meanwhile. Omit to add a version and keep every earlier one in the history."},
            "strategy_id": {"type": "string", "description": "Save as the next version of this saved Strategy (strategy_list lists them); omit for a new Strategy."},
        }),
        &["definition", "name", "description"],
    )
}

fn feature_save_schema() -> Value {
    object(
        json!({
            "source": {"type": "string", "description": "The 計算式 field of the 分析指標 screen: `input` declarations and the expression (e.g. `input primary c: equity_bar` then `rolling_mean(c.close, 20)`)."},
            "name": {"type": "string", "description": "The name, one line. A plain identifier can be written as a call in Strategy and QQL expressions."},
            "description": {"type": "string", "description": "What the value means."},
            "purpose": {"type": "string", "description": "What it is for (may be left out)."},
            "feature_id": {"type": "string", "description": "Save as the next version of this saved Feature (feature_list lists them); omit for a new Feature."},
        }),
        &["source", "name", "description"],
    )
}

fn part_save_schema() -> Value {
    object(
        json!({
            "source": {"type": "string", "description": "The fragment: `$name: value`, `input primary alias: equity_bar`, `name = expression` and `export name, ...` lines."},
            "name": {"type": "string", "description": "The part's name: letters, digits and `_`, not starting with a digit, no `__`, not ending with `_`. A later version keeps it."},
            "description": {"type": "string", "description": "What the fragment gives a script."},
            "part_id": {"type": "string", "description": "Save as the next version of this saved Part (under the same name); omit for a new Part."},
        }),
        &["source", "name", "description"],
    )
}

fn delete_schema() -> Value {
    object(
        json!({
            "strategy_id": {"type": "string", "description": "The saved Strategy to delete (`strategy_id` of strategy_list)."},
        }),
        &["strategy_id"],
    )
}

/// A tool call that failed: the `qrp: <reason>` line, and the Service's error object when
/// it refused the request.
pub struct Refusal {
    pub reason: String,
    pub error: Option<Value>,
}

impl Refusal {
    pub(crate) fn new(reason: impl Into<String>) -> Refusal {
        Refusal {
            reason: reason.into(),
            error: None,
        }
    }

    /// The text of the tool result.
    pub fn text(&self) -> String {
        match &self.error {
            Some(error) => format!(
                "quantsdig: {}\n{}\n",
                self.reason,
                json!({ "error": error })
            ),
            None => format!("quantsdig: {}\n", self.reason),
        }
    }
}

/// The answer of a call: the result object, whether it is an error (every run of a
/// Preview failed) and the PNG to show with it (`qql_chart`).
pub struct Answer {
    pub value: Value,
    pub is_error: bool,
    pub image: Option<Vec<u8>>,
}

/// Runs the tool `name` (one of `TOOLS`) with checked arguments, against the running Service
/// of the home.
pub fn call(name: &str, arguments: &Map<String, Value>) -> Result<Answer, Refusal> {
    call_with(name, arguments, service_port)
}

/// Runs the tool `name` against the Service on `port` (the Service's own `/mcp`, mcp.rs).
pub fn call_at(port: u16, name: &str, arguments: &Map<String, Value>) -> Result<Answer, Refusal> {
    call_with(name, arguments, || Ok(port))
}

fn call_with(
    name: &str,
    arguments: &Map<String, Value>,
    port: impl FnOnce() -> Result<u16, Refusal>,
) -> Result<Answer, Refusal> {
    // Arguments first: a wrong call is corrected without a running Service.
    let call = Call::parse(name, arguments)?;
    if let Call::Check(None, _) = call {
        return Ok(Answer {
            value: json!({ "help": dsl_help() }),
            is_error: false,
            image: None,
        });
    }
    if let Call::Handbook(value) = call {
        return Ok(Answer {
            value,
            is_error: false,
            image: None,
        });
    }
    if let Call::Skill(text) = &call {
        return Ok(Answer {
            value: json!({ "skill": text }),
            is_error: false,
            image: None,
        });
    }
    if let Call::Examples(kind) = &call {
        let mut examples = qql_examples(kind.as_deref());
        // With a running Service the examples' periods end at the data's last day; without
        // one they stay as written (the answer needs no Service).
        if let Ok(port) = port()
            && let Ok(context) = exchange(port, "GET", "/api/features/context", None)
        {
            place_examples(&mut examples, &context["context"]);
            // The synthetic demo holds the last 31 days of its pairs: the currency examples,
            // written over three years of a real pair, run on those bars there. With real
            // data they stay as written (their meaning is the real bars').
            if context["demo"] == true
                && let Ok(pairs) = exchange(port, "GET", "/api/fx/pairs", None)
            {
                let today = qrp_data::Date(
                    ((crate::clock::now_millis() as i64 + JST_MS).div_euclid(DAY_MS)) as i32,
                );
                place_fx_examples(&mut examples, &pairs, today);
            }
        }
        return Ok(Answer {
            value: examples,
            is_error: false,
            image: None,
        });
    }
    let port = port()?;
    let ok = |value| Answer {
        value,
        is_error: false,
        image: None,
    };
    match call {
        Call::List(id, version, brief) => list(port, id.as_deref(), version, brief).map(ok),
        Call::Diff(new, id, version) => diff(port, &new, &id, version).map(ok),
        Call::Features => features(port).map(ok),
        Call::Check(Some(definition), help) => check(port, definition, help).map(ok),
        Call::Check(None, _) | Call::Examples(_) | Call::Skill(_) | Call::Handbook(_) => {
            unreachable!("answered above")
        }
        Call::Preview(preview) => run_previews(port, &preview),
        Call::Details(body) => post_json(port, "/api/strategies/preview/details", &body).map(ok),
        Call::Save(body) => save(port, body).map(ok),
        Call::Delete(id) => delete(port, &id).map(ok),
        Call::Library(kind, body) => save_library(port, kind, &body).map(ok),
        Call::Results(query) => exchange(port, "GET", &format!("/api/qql/history?{query}"), None)
            .map(|mut found| {
                let with_url = |run: &mut Value| {
                    if let Some(page) = run["page"].as_str() {
                        run["page_url"] = json!(format!("http://127.0.0.1:{port}{page}"));
                    }
                };
                match found["runs"].as_array_mut() {
                    Some(runs) => runs.iter_mut().for_each(with_url),
                    None => with_url(&mut found),
                }
                ok(found)
            }),
        Call::Qql(query, explain) => post_json(
            port,
            "/api/qql/run",
            &json!({"query": query.clone(), "caller": "ai", "explain": explain}),
        )
        .map(|mut result| {
            // What was asked, in a few keys beside the result (旧番号 1923): an answer handed on to a
            // person or a note then says which period and which instruments its numbers are of.
            if let Some(answer) = result.as_object_mut() {
                answer.entry("asked").or_insert(asked_of(&query));
                let columns = answer.get("columns").cloned().unwrap_or(Value::Null);
                if let Some(units) = column_units_of(&query, &columns) {
                    answer.entry("column_units").or_insert(units);
                }
            }
            // This run's result page (it does not change with later runs of the query) as a
            // link the user can open on this machine.
            if let Some(page) = result["run_page"].as_str().or(result["page"].as_str()) {
                result["page_url"] = json!(format!("http://127.0.0.1:{port}{page}"));
            }
            ok(result)
        }),
        Call::Chart(run_id, chart) => run_chart(port, &run_id, chart.as_deref()),
        Call::Window(body) => post_json(port, "/api/qql/window", &body).map(ok),
        Call::Cancel(None) => exchange(port, "GET", "/api/qql/jobs", None).map(ok),
        Call::Cancel(Some(job)) => {
            post_json(port, &format!("/api/qql/jobs/{job}/cancel"), &json!({})).map(ok)
        }
        Call::Finish(job) => {
            post_json(port, &format!("/api/qql/jobs/{job}/finish"), &json!({})).map(ok)
        }
        Call::Sweep(method, path, body) => exchange(port, method, &path, body.as_ref()).map(ok),
    }
}

/// The keys of a `qql_run` query that say what its numbers are of, as the query wrote them.
const ASKED_KEYS: [&str; 8] = [
    "kind", "period", "from", "to", "asset", "assets", "universe", "frame",
];
/// The longest a value of [`ASKED_KEYS`] is copied (its JSON text, in characters).
const ASKED_VALUE_MOST: usize = 300;

/// `asked` of a `qql_run` answer: the keys of [`ASKED_KEYS`] the query wrote, copied as they
/// are (a key it left out is left out, not filled in with a default; the canonical form is in
/// the saved run). A value over [`ASKED_VALUE_MOST`] characters is not copied: the key says so
/// instead. The whole query is not copied (it is what the caller wrote, and the largest field
/// of an answer, runtime.md 1.3).
fn asked_of(query: &Value) -> Value {
    let mut asked = serde_json::Map::new();
    for key in ASKED_KEYS {
        let Some(value) = query.get(key).filter(|value| !value.is_null()) else {
            continue;
        };
        let text = value.to_string();
        asked.insert(
            key.to_owned(),
            if text.chars().count() <= ASKED_VALUE_MOST {
                value.clone()
            } else {
                json!(format!(
                    "(over {ASKED_VALUE_MOST} characters: see run_page)"
                ))
            },
        );
    }
    Value::Object(asked)
}

/// What a `search` answer's aggregate columns are in, for the columns whose unit follows
/// from what the query wrote (`column_units` of a `qql_run` answer, 旧番号 1923). A column is
/// named only when its `agg` expression is one of these and the unit is then certain:
/// `count`, `days`, `known` are counts; `win` is a share between 0 and 1; `rank_corr` is a
/// correlation; `t_nonoverlap` is a t value; `mean`, `median`, `std`, `min`, `max`,
/// `quantile`, `daily_mean`, `daily_excess` of a `measure` column that is exactly
/// `fwd_return(h)` or `fwd_excess(h)` are a return as a fraction (0.01 is 1%). A column of
/// any other expression (over a `let` column, a sum of columns, a `group_by` key) is left
/// out: its unit is the expression's, which is not read here. The trade columns of an
/// `fx_trial` are fixed by the spec (see [`fx_trial_column_units`]). `None` when no column is
/// named or the query is another kind.
fn column_units_of(query: &Value, columns: &Value) -> Option<Value> {
    match query
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("search")
    {
        "search" => search_column_units(query, columns),
        "fx_trial" => fx_trial_column_units(columns),
        _ => None,
    }
}

/// The fixed columns of an `fx_trial`'s trades (qql.md §2.11: `columns` of the answer), by
/// what the spec says they are: `entry_time` / `exit_time` Japan time; `entry_price` /
/// `exit_price` / `stop_price` / `take_price` a price of the pair (the quote currency per
/// base: `pair` and `pip_size` of the answer); `return` a fraction of the entry price
/// (0.01 is 1%, with the fees and carry taken off); every `…pips` column (`pips`,
/// `best_pips`, `worst_pips`, `entry_spread_pips`, `after_entry_<n>_pips` …) pips of the
/// pair; `bars` and `waited_bars` a number of bars; `best_bar` / `worst_bar` a bar number
/// (the entry bar is 1). `side` and `reason` are names, and a column the spec does not
/// state a unit for is left out.
fn fx_trial_column_units(columns: &Value) -> Option<Value> {
    let mut units = serde_json::Map::new();
    for name in columns.as_array()?.iter().filter_map(Value::as_str) {
        let unit = match name {
            "entry_time" | "exit_time" | "decided_time" => "time_japan",
            "entry_price" | "exit_price" | "stop_price" | "take_price" => "price",
            "return" => "return_fraction",
            "bars" | "waited_bars" => "bars",
            "best_bar" | "worst_bar" => "bar_number",
            name if name.ends_with("_pips") || name == "pips" => "pips",
            _ => continue,
        };
        units.insert(name.to_owned(), json!(unit));
    }
    (!units.is_empty()).then_some(Value::Object(units))
}

fn search_column_units(query: &Value, columns: &Value) -> Option<Value> {
    let columns = columns.as_array()?;
    let agg = query.get("agg")?.as_object()?;
    let measure = query.get("measure").and_then(Value::as_object);
    // `fwd_return(5)`, `fwd_excess(20)`: the horizon is a whole number of days.
    let is_return = |name: &str| {
        let Some(text) = measure.and_then(|m| m.get(name)).and_then(Value::as_str) else {
            return false;
        };
        let text = text.trim();
        ["fwd_return(", "fwd_excess("].iter().any(|head| {
            text.strip_prefix(head)
                .and_then(|rest| rest.strip_suffix(')'))
                .is_some_and(|days| !days.is_empty() && days.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    let mut units = serde_json::Map::new();
    for (name, expr) in agg {
        if !columns.iter().any(|c| c == name.as_str()) {
            continue;
        }
        let Some(text) = expr.as_str().map(str::trim) else {
            continue;
        };
        let Some((head, rest)) = text.split_once('(') else {
            continue;
        };
        let Some(inner) = rest.strip_suffix(')') else {
            continue;
        };
        let unit = match head.trim() {
            "count" | "days" | "known" => "count",
            "win" => "share_0_to_1",
            "rank_corr" => "correlation",
            "t_nonoverlap" => "t_value",
            "mean" | "median" | "std" | "min" | "max" | "quantile" | "daily_mean"
            | "daily_excess" => {
                let first = inner.split(',').next().unwrap_or_default().trim();
                if is_return(first) {
                    "return_fraction"
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        units.insert(name.clone(), json!(unit));
    }
    (!units.is_empty()).then_some(Value::Object(units))
}

/// `qql_chart`: the run's charts, or one chart's PNG with the values it draws.
fn run_chart(port: u16, run_id: &str, chart: Option<&str>) -> Result<Answer, Refusal> {
    let listed = exchange(port, "GET", &format!("/api/qql/runs/{run_id}/charts"), None)?;
    let charts = listed["charts"].as_array().cloned().unwrap_or_default();
    let page_url = format!("http://127.0.0.1:{port}/qql/run/{run_id}");
    let Some(id) = chart else {
        return Ok(Answer {
            value: json!({
                "run_id": run_id,
                "charts": charts.iter().map(|c| json!({"id": c["id"], "title": c["title"]})).collect::<Vec<_>>(),
                "page_url": page_url,
            }),
            is_error: false,
            image: None,
        });
    };
    let Some(n) = charts.iter().position(|c| c["id"] == id) else {
        let ids: Vec<&str> = charts.iter().filter_map(|c| c["id"].as_str()).collect();
        return Err(Refusal::new(format!(
            "qql_chart: run {run_id} has no chart `{id}`; its charts: {}",
            if ids.is_empty() {
                "none".to_owned()
            } else {
                ids.join(", ")
            }
        )));
    };
    // The list has every chart whole but each run's (named only), read at its `data`.
    let definition = if charts[n].get("unit").is_none() {
        exchange(
            port,
            "GET",
            charts[n]["data"].as_str().unwrap_or_default(),
            None,
        )?
    } else {
        charts[n].clone()
    };
    let path = charts[n]["image"].as_str().unwrap_or_default().to_owned();
    let (status, mut reader) = send(port, "GET", &path, None)?;
    let mut png = Vec::new();
    reader
        .read_to_end(&mut png)
        .map_err(|e| Refusal::new(format!("GET {path}: {e}")))?;
    if status != 200 {
        let error: Value = serde_json::from_slice(&png).unwrap_or_default();
        return Err(service_error(status, &error["error"]));
    }
    let mut value = qrp_qql::charts::summary(&definition);
    value["run_id"] = json!(run_id);
    value["file"] = charts[n]["file"].clone();
    value["page_url"] = json!(page_url);
    Ok(Answer {
        value,
        is_error: false,
        image: Some(png),
    })
}

enum Call {
    /// The Strategy and version `strategy_list` keeps (none: all) and whether the definitions are left out.
    List(Option<String>, Option<u64>, bool),
    /// The new definition, the Strategy and the version (none: the latest shown) of `strategy_diff`.
    Diff(Value, String, Option<u64>),
    Features,
    /// The definition to check (none: only the Help) and whether to add the Help.
    Check(Option<Value>, bool),
    Preview(Preview),
    Details(Value),
    /// The body of `POST /api/strategies`.
    Save(Value),
    /// The Strategy `strategy_delete` deletes.
    Delete(String),
    /// The body of `POST /api/features` (`feature_save`) or `POST /api/parts` (`part_save`).
    Library(Library, Value),
    /// The kind of `qql_examples` to return (none: all).
    Examples(Option<String>),
    /// The text of the skill `qql_examples` was asked for.
    Skill(&'static str),
    /// What `handbook_search` or `handbook_read` found.
    Handbook(Value),
    /// The query of `POST /api/qql/run`, and whether only its plan is asked for.
    Qql(Value, bool),
    /// The run of `qql_chart` and its chart (none: the list).
    Chart(String, Option<String>),
    /// The body of `POST /api/qql/window`.
    Window(Value),
    /// The query string of `GET /api/qql/history` that `qql_results` reads.
    Results(String),
    /// The sweep `qql_cancel` stops (none: the list of those going).
    Cancel(Option<u64>),
    /// The sweep with `narrow` that `qql_cancel` with `finish` asks to add no more stages.
    Finish(u64),
    /// A request of `qql_sweep` to the Service: the method, the path and the body.
    Sweep(&'static str, String, Option<Value>),
}

struct Preview {
    /// The request without `parameters`.
    base: Map<String, Value>,
    sets: Vec<Value>,
    slippage_bps: f64,
}

/// Refuses keys a tool does not take, naming them and the keys it takes.
fn only(name: &str, arguments: &Map<String, Value>, takes: &[&str]) -> Result<(), Refusal> {
    let unexpected: Vec<&str> = arguments
        .keys()
        .map(String::as_str)
        .filter(|key| !takes.contains(key))
        .collect();
    if unexpected.is_empty() {
        return Ok(());
    }
    let takes = if takes.is_empty() {
        "takes no arguments".to_owned()
    } else {
        format!("takes {}", takes.join(", "))
    };
    Err(Refusal::new(format!(
        "{name} {takes}; unexpected: {}",
        unexpected.join(", ")
    )))
}

/// `version` of a call: a whole number from 1, or none.
fn version_of(name: &str, arguments: &Map<String, Value>) -> Result<Option<u64>, Refusal> {
    match arguments.get("version") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|version| *version > 0)
            .map(Some)
            .ok_or_else(|| {
                Refusal::new(format!("{name}: `version` must be a whole number from 1"))
            }),
    }
}

fn string<'a>(
    name: &str,
    arguments: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, Refusal> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(Refusal::new(format!("{name}: `{key}` must be a string"))),
    }
}

fn required<'a>(
    name: &str,
    arguments: &'a Map<String, Value>,
    key: &str,
    what: &str,
) -> Result<&'a Value, Refusal> {
    match arguments.get(key) {
        None | Some(Value::Null) => Err(Refusal::new(format!("{name} needs `{key}`: {what}"))),
        Some(value) => Ok(value),
    }
}

fn number(
    name: &str,
    arguments: &Map<String, Value>,
    key: &str,
    what: &str,
) -> Result<f64, Refusal> {
    match required(name, arguments, key, what)? {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        _ => Err(Refusal::new(format!("{name}: `{key}` must be a number"))),
    }
}

/// The `definition` argument, its keys and their types checked.
fn definition(name: &str, value: &Value) -> Result<Value, Refusal> {
    let Value::Object(fields) = value else {
        return Err(Refusal::new(format!(
            "{name}: `definition` must be an object"
        )));
    };
    let inner = format!("{name}: definition");
    only(&inner, fields, &["script"])?;
    match fields.get("script") {
        Some(Value::String(_)) => {}
        None | Some(Value::Null) => {
            return Err(Refusal::new(format!(
                "{name} needs `definition.script` (a string)"
            )));
        }
        Some(_) => {
            return Err(Refusal::new(format!(
                "{name}: `definition.script` must be a string"
            )));
        }
    }
    Ok(value.clone())
}

/// One run's parameters: an object of numbers and booleans; `at` names where it was.
fn parameters(name: &str, value: &Value, at: &str) -> Result<Value, Refusal> {
    let Value::Object(map) = value else {
        return Err(Refusal::new(format!("{name}: `{at}` must be an object")));
    };
    for (key, v) in map {
        if !matches!(v, Value::Number(_) | Value::Bool(_)) {
            return Err(Refusal::new(format!(
                "{name}: `{at}.{key}` must be a number or a boolean"
            )));
        }
    }
    Ok(value.clone())
}

impl Call {
    fn parse(name: &str, arguments: &Map<String, Value>) -> Result<Call, Refusal> {
        match name {
            "handbook_search" => {
                only(name, arguments, &["query", "limit"])?;
                let query = arguments
                    .get("query")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|query| !query.is_empty())
                    .ok_or_else(|| {
                        Refusal::new(format!("{name} needs `query`: a few words to look for"))
                    })?;
                let limit = match arguments.get("limit") {
                    None | Some(Value::Null) => 8,
                    Some(limit) => limit
                        .as_u64()
                        .filter(|limit| (1..=20).contains(limit))
                        .ok_or_else(|| {
                            Refusal::new(format!(
                                "{name}: `limit` must be a whole number from 1 to 20"
                            ))
                        })? as usize,
                };
                Ok(Call::Handbook(crate::mcp_handbook::search(query, limit)))
            }
            "handbook_read" => {
                only(name, arguments, &["chapter", "section"])?;
                let text = |key: &str| match arguments.get(key) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(text)) => Ok(Some(text.as_str())),
                    Some(_) => Err(Refusal::new(format!("{name}: `{key}` must be a string"))),
                };
                let (chapter, section) = (text("chapter")?, text("section")?);
                if chapter.is_none() && section.is_some() {
                    return Err(Refusal::new(format!(
                        "{name}: `section` is given with `chapter`"
                    )));
                }
                crate::mcp_handbook::read(chapter, section)
                    .map(Call::Handbook)
                    .map_err(|why| Refusal::new(format!("{name}: {why}")))
            }
            "strategy_list" => {
                only(name, arguments, &["strategy_id", "version", "brief"])?;
                let id = string(name, arguments, "strategy_id")?.map(str::to_owned);
                let version = version_of(name, arguments)?;
                if version.is_some() && id.is_none() {
                    return Err(Refusal::new(format!(
                        "{name}: `version` is given with `strategy_id`"
                    )));
                }
                // Without a Strategy named the list is every Strategy's every version: brief
                // unless asked otherwise, so the first call of a session stays small.
                let brief = match arguments.get("brief") {
                    None | Some(Value::Null) => id.is_none(),
                    Some(Value::Bool(brief)) => *brief,
                    Some(_) => {
                        return Err(Refusal::new(format!("{name}: `brief` must be a boolean")));
                    }
                };
                Ok(Call::List(id, version, brief))
            }
            "strategy_diff" => {
                only(name, arguments, &["definition", "strategy_id", "version"])?;
                let value = required(
                    name,
                    arguments,
                    "definition",
                    "the changed definition (as strategy_check takes it)",
                )?;
                let new = definition(name, value)?;
                let id = string(name, arguments, "strategy_id")?.ok_or_else(|| {
                    Refusal::new(format!(
                        "{name} needs `strategy_id`: the saved Strategy to compare with"
                    ))
                })?;
                Ok(Call::Diff(new, id.to_owned(), version_of(name, arguments)?))
            }
            "feature_list" => {
                only(name, arguments, &[])?;
                Ok(Call::Features)
            }
            "strategy_check" => {
                only(name, arguments, &["definition", "help"])?;
                let help = match arguments.get("help") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(help)) => *help,
                    Some(_) => {
                        return Err(Refusal::new(format!("{name}: `help` must be a boolean")));
                    }
                };
                match arguments.get("definition").filter(|v| !v.is_null()) {
                    Some(value) => Ok(Call::Check(Some(definition(name, value)?), help)),
                    None if help => Ok(Call::Check(None, true)),
                    None => Err(Refusal::new(format!(
                        "{name} needs `definition`: the definition to check (or `help: true` for the DigScript reference)"
                    ))),
                }
            }
            "strategy_preview" => Self::preview(name, arguments),
            "qql_run" => {
                only(name, arguments, &["query", "explain"])?;
                let explain = match arguments.get("explain") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(explain)) => *explain,
                    Some(_) => {
                        return Err(Refusal::new(format!("{name}: `explain` must be a boolean")));
                    }
                };
                match required(name, arguments, "query", "the search to run")? {
                    query @ Value::Object(_) => Ok(Call::Qql(query.clone(), explain)),
                    _ => Err(Refusal::new(format!("{name}: `query` must be an object"))),
                }
            }
            "qql_chart" => {
                only(name, arguments, &["run_id", "chart"])?;
                let run_id = match required(name, arguments, "run_id", "qql_run's run_id")? {
                    Value::String(id)
                        if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) =>
                    {
                        id.to_ascii_lowercase()
                    }
                    _ => {
                        return Err(Refusal::new(format!(
                            "{name}: `run_id` must be qql_run's run_id (64 hex digits)"
                        )));
                    }
                };
                match arguments.get("chart") {
                    None | Some(Value::Null) => Ok(Call::Chart(run_id, None)),
                    Some(Value::String(chart)) => Ok(Call::Chart(run_id, Some(chart.clone()))),
                    Some(_) => Err(Refusal::new(format!("{name}: `chart` must be a string"))),
                }
            }
            "qql_window" => {
                only(name, arguments, &["run_id", "run", "window"])?;
                let run_id = match required(name, arguments, "run_id", "qql_run's run_id")? {
                    Value::String(id)
                        if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) =>
                    {
                        id.to_ascii_lowercase()
                    }
                    _ => {
                        return Err(Refusal::new(format!(
                            "{name}: `run_id` must be qql_run's run_id (64 hex digits)"
                        )));
                    }
                };
                let index = |key: &str, what: &str| match required(name, arguments, key, what)? {
                    Value::Number(n) if n.as_u64().is_some() => Ok(n.clone()),
                    _ => Err(Refusal::new(format!(
                        "{name}: `{key}` must be a whole number from 0"
                    ))),
                };
                let (run, window) = (
                    index("run", "the index in the result's `runs`")?,
                    index("window", "the index in the result's `rows`")?,
                );
                Ok(Call::Window(
                    json!({"run_id": run_id, "run": run, "window": window}),
                ))
            }
            "strategy_delete" => {
                only(name, arguments, &["strategy_id"])?;
                let id = string(name, arguments, "strategy_id")?
                    .filter(|id| !id.is_empty() && !id.contains(['/', '?', '#', ' ']))
                    .ok_or_else(|| {
                        Refusal::new(format!(
                            "{name} needs `strategy_id`: the saved Strategy to delete (strategy_list lists them)"
                        ))
                    })?;
                Ok(Call::Delete(id.to_owned()))
            }
            "qql_results" => {
                only(name, arguments, &["run_id", "kind", "limit", "before"])?;
                // Ids, kinds and times are letters, digits and - _ : . only: anything else is
                // refused here, so that nothing needs escaping in the query string.
                let plain = |text: &str| {
                    !text.is_empty()
                        && text.len() <= 80
                        && text
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c))
                };
                let mut pairs = Vec::new();
                for key in ["run_id", "kind", "before"] {
                    if let Some(text) = string(name, arguments, key)? {
                        if !plain(text) {
                            return Err(Refusal::new(format!(
                                "{name}: `{key}` is not one of the history's values"
                            )));
                        }
                        pairs.push(format!("{key}={text}"));
                    }
                }
                match arguments.get("limit") {
                    None | Some(Value::Null) => {}
                    Some(limit) => {
                        let limit =
                            limit
                                .as_u64()
                                .filter(|n| (1..=50).contains(n))
                                .ok_or_else(|| {
                                    Refusal::new(format!(
                                        "{name}: `limit` must be a whole number from 1 to 50"
                                    ))
                                })?;
                        pairs.push(format!("limit={limit}"));
                    }
                }
                if pairs.len() > 1 && pairs[0].starts_with("run_id=") {
                    return Err(Refusal::new(format!("{name}: `run_id` is given alone")));
                }
                Ok(Call::Results(pairs.join("&")))
            }
            "qql_cancel" => {
                only(name, arguments, &["job", "finish"])?;
                let finish = match arguments.get("finish") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(finish)) => *finish,
                    Some(_) => {
                        return Err(Refusal::new(format!(
                            "{name}: `finish` must be true or false"
                        )));
                    }
                };
                match arguments.get("job") {
                    None | Some(Value::Null) if finish => Err(Refusal::new(format!(
                        "{name}: `finish` needs the `job` to finish (the `job` of the list without it)"
                    ))),
                    None | Some(Value::Null) => Ok(Call::Cancel(None)),
                    Some(Value::Number(n)) if n.as_u64().is_some_and(|job| job > 0) => {
                        let job = n.as_u64().expect("checked");
                        Ok(if finish {
                            Call::Finish(job)
                        } else {
                            Call::Cancel(Some(job))
                        })
                    }
                    Some(_) => Err(Refusal::new(format!(
                        "{name}: `job` must be a whole number from 1 (the `job` of the list without it)"
                    ))),
                }
            }
            "qql_sweep" => {
                only(
                    name,
                    arguments,
                    &["action", "query", "sweep", "offset", "limit", "order_by"],
                )?;
                let action = string(name, arguments, "action")?.ok_or_else(|| {
                    Refusal::new(format!(
                        "{name} needs `action`: start, status, rows, cancel, resume or delete"
                    ))
                })?;
                // The id is `<8 hex digits>-<number>`: nothing else is put in a path.
                let sweep = match string(name, arguments, "sweep")? {
                    None => None,
                    Some(id) => match id.split_once('-') {
                        Some((mark, number))
                            if mark.len() == 8
                                && mark.chars().all(|c| c.is_ascii_hexdigit())
                                && !number.is_empty()
                                && number.len() <= 12
                                && number.chars().all(|c| c.is_ascii_digit()) =>
                        {
                            Some(id)
                        }
                        _ => {
                            return Err(Refusal::new(format!(
                                "{name}: `sweep` is the `sweep` of start's answer (like `1a2b3c4d-1`)"
                            )));
                        }
                    },
                };
                let needs = || {
                    sweep.ok_or_else(|| {
                        Refusal::new(format!("{name} `{action}` needs `sweep` (start's answer)"))
                    })
                };
                let not_with = |keys: &[&str]| match keys
                    .iter()
                    .find(|key| arguments.get(**key).is_some_and(|value| !value.is_null()))
                {
                    Some(key) => Err(Refusal::new(format!(
                        "{name}: `{key}` is not for `{action}`"
                    ))),
                    None => Ok(()),
                };
                match action {
                    "start" => {
                        not_with(&["sweep", "offset", "limit", "order_by"])?;
                        let query =
                            required(name, arguments, "query", "the fx_trial_vary to sweep")?;
                        if !query.is_object() {
                            return Err(Refusal::new(format!("{name}: `query` must be an object")));
                        }
                        Ok(Call::Sweep(
                            "POST",
                            "/api/qql/sweeps".to_owned(),
                            Some(json!({"query": query})),
                        ))
                    }
                    "status" => {
                        not_with(&["query", "offset", "limit", "order_by"])?;
                        Ok(Call::Sweep(
                            "GET",
                            match sweep {
                                Some(id) => format!("/api/qql/sweeps/{id}"),
                                None => "/api/qql/sweeps".to_owned(),
                            },
                            None,
                        ))
                    }
                    "rows" => {
                        not_with(&["query"])?;
                        let id = needs()?;
                        let mut pairs = Vec::new();
                        let whole = |key: &str,
                                     least: u64,
                                     most: u64|
                         -> Result<Option<u64>, Refusal> {
                            match arguments.get(key) {
                                None | Some(Value::Null) => Ok(None),
                                Some(value) => value
                                    .as_u64()
                                    .filter(|n| (least..=most).contains(n))
                                    .map(Some)
                                    .ok_or_else(|| {
                                        Refusal::new(format!(
                                            "{name}: `{key}` must be a whole number from {least} to {most}"
                                        ))
                                    }),
                            }
                        };
                        if let Some(offset) = whole("offset", 0, u64::from(u32::MAX))? {
                            pairs.push(format!("offset={offset}"));
                        }
                        // The page is small by default: a sweep has far more rows than a reply
                        // should hold, so the rows come by page or by `order_by` and a small limit.
                        pairs.push(format!("limit={}", whole("limit", 1, 200)?.unwrap_or(20)));
                        if let Some(order) = string(name, arguments, "order_by")? {
                            let mut words = order.split(' ');
                            let column = words.next().unwrap_or_default();
                            let direction = words.next();
                            let plain = !column.is_empty()
                                && column.len() <= 40
                                && column
                                    .chars()
                                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                                && matches!(direction, None | Some("asc" | "desc"))
                                && words.next().is_none();
                            if !plain {
                                return Err(Refusal::new(format!(
                                    "{name}: `order_by` is `<column>` or `<column> desc`, a column of the answer's `columns`"
                                )));
                            }
                            pairs.push(format!(
                                "order_by={column}{}",
                                direction.map_or(String::new(), |d| format!("%20{d}"))
                            ));
                        }
                        Ok(Call::Sweep(
                            "GET",
                            format!("/api/qql/sweeps/{id}/rows?{}", pairs.join("&")),
                            None,
                        ))
                    }
                    "cancel" | "resume" | "delete" => {
                        not_with(&["query", "offset", "limit", "order_by"])?;
                        let id = needs()?;
                        Ok(Call::Sweep(
                            "POST",
                            format!("/api/qql/sweeps/{id}/{action}"),
                            Some(json!({})),
                        ))
                    }
                    _ => Err(Refusal::new(format!(
                        "{name}: `action` is start, status, rows, cancel, resume or delete"
                    ))),
                }
            }
            "qql_examples" => {
                only(name, arguments, &["kind", "skill"])?;
                let kind = arguments.get("kind").filter(|kind| !kind.is_null());
                match arguments.get("skill") {
                    None | Some(Value::Null) => {}
                    Some(skill) => {
                        let text = skill
                            .as_str()
                            .filter(|_| kind.is_none())
                            .and_then(crate::mcp_skills::named);
                        return text.map(Call::Skill).ok_or_else(|| {
                            Refusal::new(format!(
                                "{name}: `skill` must be one of {} and is given without `kind`",
                                crate::mcp_skills::names().join(", ")
                            ))
                        });
                    }
                }
                match arguments.get("kind") {
                    None | Some(Value::Null) => Ok(Call::Examples(None)),
                    Some(Value::String(kind)) if EXAMPLE_KINDS.contains(&kind.as_str()) => {
                        Ok(Call::Examples(Some(kind.clone())))
                    }
                    Some(_) => Err(Refusal::new(format!(
                        "{name}: `kind` must be one of {}",
                        EXAMPLE_KINDS.join(", ")
                    ))),
                }
            }
            "strategy_details" => {
                only(
                    name,
                    arguments,
                    &[
                        "preview_id",
                        "kind",
                        "page",
                        "from",
                        "to",
                        "instrument_id",
                        "status",
                        "outcome",
                    ],
                )?;
                let mut body = Map::new();
                for key in ["preview_id", "kind"] {
                    let value = string(name, arguments, key)?
                        .ok_or_else(|| Refusal::new(format!("{name} needs `{key}`")))?;
                    body.insert(key.into(), json!(value));
                }
                for key in ["from", "to", "instrument_id", "status", "outcome"] {
                    if let Some(value) = string(name, arguments, key)? {
                        body.insert(key.into(), json!(value));
                    }
                }
                match arguments.get("page") {
                    None | Some(Value::Null) => {}
                    Some(Value::Number(n)) if n.as_u64().is_some() => {
                        body.insert("page".into(), json!(n));
                    }
                    Some(_) => {
                        return Err(Refusal::new(format!(
                            "{name}: `page` must be an integer from 0"
                        )));
                    }
                }
                Ok(Call::Details(Value::Object(body)))
            }
            "strategy_save" => {
                only(
                    name,
                    arguments,
                    &[
                        "definition",
                        "name",
                        "description",
                        "strategy_id",
                        "replaces",
                    ],
                )?;
                let value = required(
                    name,
                    arguments,
                    "definition",
                    "the definition to save (as strategy_check takes it)",
                )?;
                let Value::Object(mut body) = definition(name, value)? else {
                    unreachable!("definition() checks an object")
                };
                for (key, what) in [
                    ("name", "the Strategy's name, one line"),
                    ("description", "what the version does (may be empty)"),
                ] {
                    let value = string(name, arguments, key)?
                        .ok_or_else(|| Refusal::new(format!("{name} needs `{key}`: {what}")))?;
                    body.insert(key.into(), json!(value));
                }
                let id = string(name, arguments, "strategy_id")?;
                match arguments.get("replaces") {
                    None | Some(Value::Null) => {}
                    Some(Value::Number(n))
                        if id.is_some() && n.as_u64().is_some_and(|version| version > 0) =>
                    {
                        body.insert("overwrite".into(), json!(true));
                        body.insert("replaces".into(), json!(n));
                    }
                    Some(_) => {
                        return Err(Refusal::new(format!(
                            "{name}: `replaces` must be a version (a whole number from 1) and needs `strategy_id`"
                        )));
                    }
                }
                if let Some(id) = id {
                    body.insert("strategy_id".into(), json!(id));
                }
                // The MCP client's approval of this call is the human confirmation the
                // screen's save modal gives (runtime.md §1.3).
                body.insert("human_confirmed".into(), json!(true));
                Ok(Call::Save(Value::Object(body)))
            }
            "feature_save" => {
                only(
                    name,
                    arguments,
                    &["source", "name", "description", "purpose", "feature_id"],
                )?;
                let mut body = Map::new();
                for (key, what) in [
                    ("source", "the 計算式 of the 分析指標 screen"),
                    ("name", "the Feature's name, one line"),
                    ("description", "what the value means"),
                ] {
                    let value = string(name, arguments, key)?
                        .ok_or_else(|| Refusal::new(format!("{name} needs `{key}`: {what}")))?;
                    body.insert(key.into(), json!(value));
                }
                for key in ["purpose", "feature_id"] {
                    if let Some(value) = string(name, arguments, key)? {
                        body.insert(key.into(), json!(value));
                    }
                }
                // The MCP client's approval of this call is the human confirmation the
                // screen's save gives (runtime.md §1.3, the same as `strategy_save`).
                body.insert("human_confirmed".into(), json!(true));
                Ok(Call::Library(Library::Feature, Value::Object(body)))
            }
            "part_save" => {
                only(
                    name,
                    arguments,
                    &["source", "name", "description", "part_id"],
                )?;
                let mut body = Map::new();
                for (key, what) in [
                    ("source", "the fragment"),
                    ("name", "the part's name"),
                    ("description", "what the fragment gives a script"),
                ] {
                    let value = string(name, arguments, key)?
                        .ok_or_else(|| Refusal::new(format!("{name} needs `{key}`: {what}")))?;
                    body.insert(key.into(), json!(value));
                }
                if let Some(value) = string(name, arguments, "part_id")? {
                    body.insert("part_id".into(), json!(value));
                }
                body.insert("human_confirmed".into(), json!(true));
                Ok(Call::Library(Library::Part, Value::Object(body)))
            }
            _ => Err(Refusal::new(format!("unknown tool: {name}"))),
        }
    }

    fn preview(name: &str, arguments: &Map<String, Value>) -> Result<Call, Refusal> {
        only(
            name,
            arguments,
            &[
                "strategy_id",
                "version",
                "definition",
                "parameters",
                "parameter_sets",
                "from",
                "to",
                "initial_cash",
                "commission_rate",
                "provider",
                "slippage_bps",
                "minimum_purchasable_lots",
                "target_gross_budget_jpy",
                "budget_follows_cash",
                "max_positions",
            ],
        )?;
        let mut base = Map::new();
        let strategy_id = string(name, arguments, "strategy_id")?;
        let saved_version = arguments.get("version").filter(|v| !v.is_null());
        let inline = arguments.get("definition").filter(|v| !v.is_null());
        match (strategy_id, saved_version, inline) {
            (Some(id), Some(version), None) => {
                let version = version.as_u64().filter(|v| *v >= 1).ok_or_else(|| {
                    Refusal::new(format!("{name}: `version` must be an integer from 1"))
                })?;
                base.insert("strategy_id".into(), json!(id));
                base.insert("version".into(), json!(version));
            }
            (None, None, Some(value)) => {
                base.insert("definition".into(), definition(name, value)?);
            }
            (Some(_), None, None) => {
                return Err(Refusal::new(format!(
                    "{name} needs `version` with `strategy_id` (strategy_list lists the versions)"
                )));
            }
            (None, Some(_), None) => {
                return Err(Refusal::new(format!(
                    "{name} needs `strategy_id` with `version`"
                )));
            }
            (None, None, None) => {
                return Err(Refusal::new(format!(
                    "{name} needs `strategy_id` and `version` (a saved Strategy) or `definition`"
                )));
            }
            _ => {
                return Err(Refusal::new(format!(
                    "{name} takes either `strategy_id` and `version` or `definition`, not both"
                )));
            }
        }
        let sets = match (
            arguments.get("parameters").filter(|v| !v.is_null()),
            arguments.get("parameter_sets").filter(|v| !v.is_null()),
        ) {
            (Some(_), Some(_)) => {
                return Err(Refusal::new(format!(
                    "{name} takes either `parameters` (one run) or `parameter_sets` (several), not both"
                )));
            }
            (Some(value), None) => vec![parameters(name, value, "parameters")?],
            (None, Some(Value::Array(sets))) => {
                if sets.is_empty() || sets.len() > MAX_PARAMETER_SETS {
                    return Err(Refusal::new(format!(
                        "{name}: `parameter_sets` holds 1 to {MAX_PARAMETER_SETS} objects; got {}",
                        sets.len()
                    )));
                }
                sets.iter()
                    .enumerate()
                    .map(|(k, set)| parameters(name, set, &format!("parameter_sets[{k}]")))
                    .collect::<Result<_, _>>()?
            }
            (None, Some(_)) => {
                return Err(Refusal::new(format!(
                    "{name}: `parameter_sets` must be an array of objects"
                )));
            }
            (None, None) => vec![json!({})],
        };
        for key in ["from", "to"] {
            let value = string(name, arguments, key)?.ok_or_else(|| {
                Refusal::new(format!(
                    "{name} needs `{key}`: an observation day YYYY-MM-DD (strategy_list gives the data range)"
                ))
            })?;
            base.insert(key.into(), json!(value));
        }
        match required(name, arguments, "initial_cash", "the initial cash in yen")? {
            value @ (Value::Number(_) | Value::String(_)) => {
                base.insert("initial_cash".into(), value.clone());
            }
            _ => {
                return Err(Refusal::new(format!(
                    "{name}: `initial_cash` must be a number or a decimal string"
                )));
            }
        }
        number(
            name,
            arguments,
            "commission_rate",
            "the commission rate per fill (give 0 explicitly for none)",
        )?;
        let slippage_bps = number(
            name,
            arguments,
            "slippage_bps",
            "the slippage in basis points (give 0 explicitly for none)",
        )?;
        base.insert(
            "commission_rate".into(),
            arguments["commission_rate"].clone(),
        );
        base.insert("slippage_bps".into(), arguments["slippage_bps"].clone());
        let lots = required(
            name,
            arguments,
            "minimum_purchasable_lots",
            "the minimum lots of the run (an integer from 1; strategy_list `settings` shows the data settings' value to copy)",
        )?;
        if !lots.as_u64().is_some_and(|n| n >= 1) {
            return Err(Refusal::new(format!(
                "{name}: `minimum_purchasable_lots` must be an integer from 1"
            )));
        }
        base.insert("minimum_purchasable_lots".into(), lots.clone());
        let budget = required(
            name,
            arguments,
            "target_gross_budget_jpy",
            "the budget of a buy in yen (an integer from 1; strategy_list `settings` shows the data settings' value to copy)",
        )?;
        if !budget.as_u64().is_some_and(|n| n >= 1) {
            return Err(Refusal::new(format!(
                "{name}: `target_gross_budget_jpy` must be an integer from 1"
            )));
        }
        base.insert("target_gross_budget_jpy".into(), budget.clone());
        let follows = required(
            name,
            arguments,
            "budget_follows_cash",
            "whether the budget follows the Strategy's cash (true or false; strategy_list `settings` shows the data settings' value to copy)",
        )?;
        if !follows.is_boolean() {
            return Err(Refusal::new(format!(
                "{name}: `budget_follows_cash` must be true or false"
            )));
        }
        base.insert("budget_follows_cash".into(), follows.clone());
        // A null is an answer (no limit); only a missing key is refused.
        let Some(slots) = arguments.get("max_positions") else {
            return Err(Refusal::new(format!(
                "{name} needs `max_positions`: the most instruments the run holds at once (an integer from 1, or null for no limit)"
            )));
        };
        if !slots.is_null() && !slots.as_u64().is_some_and(|n| n >= 1) {
            return Err(Refusal::new(format!(
                "{name}: `max_positions` must be an integer from 1 or null"
            )));
        }
        base.insert("max_positions".into(), slots.clone());
        if let Some(provider) = arguments.get("provider").filter(|v| !v.is_null()) {
            if !provider
                .as_str()
                .is_some_and(|id| qrp_strategy::providers::Provider::from_id(id).is_some())
            {
                return Err(Refusal::new(format!(
                    "{name}: `provider` must be RATE, TACHIBANA, IB_FIXED, MOOMOO, KABU_SOR or KABU_NO_SOR"
                )));
            }
            base.insert("provider".into(), provider.clone());
        }
        Ok(Call::Preview(Preview {
            base,
            sets,
            slippage_bps,
        }))
    }
}

fn not_running() -> Refusal {
    Refusal::new(
        "the Service is not running; run the start tool (or `quantsdig start`) first: the Strategy tools use its HTTP API",
    )
}

/// The port of the running Service of the home.
fn service_port() -> Result<u16, Refusal> {
    let home = Home::resolve().map_err(|e| Refusal::new(e.to_string()))?;
    match home.running_service() {
        Ok(Some(info)) => Ok(info.port),
        Ok(None) => Err(not_running()),
        Err(error) => Err(Refusal::new(error.to_string())),
    }
}

/// Sends one request to the Service; the status and the reader at the start of the body.
fn send(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<(u16, BufReader<TcpStream>), Refusal> {
    let what = |error: std::io::Error| Refusal::new(format!("{method} {path}: {error}"));
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
        Ok(stream) => stream,
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            return Err(not_running());
        }
        Err(error) => return Err(what(error)),
    };
    stream.set_read_timeout(Some(READ_TIMEOUT)).map_err(what)?;
    let body = body.map(Value::to_string);
    let headers = match &body {
        Some(body) => format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ),
        None => String::new(),
    };
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}Connection: close\r\n\r\n{}",
        body.unwrap_or_default()
    )
    .map_err(what)?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(what)?;
    let status = line
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| Refusal::new(format!("{method} {path}: malformed response")))?;
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(what)? == 0 || line == "\r\n" {
            break;
        }
    }
    Ok((status, reader))
}

/// A JSON request: the answer, or the Service's error as a refusal.
fn exchange(port: u16, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Refusal> {
    let (status, mut reader) = send(port, method, path, body)?;
    let mut text = String::new();
    reader
        .read_to_string(&mut text)
        .map_err(|e| Refusal::new(format!("{method} {path}: {e}")))?;
    let value: Value = crate::exact_json::from_str(&text)
        .map_err(|_| Refusal::new(format!("{method} {path}: {status} {text}")))?;
    if (200..300).contains(&status) {
        Ok(value)
    } else {
        Err(service_error(status, &value["error"]))
    }
}

/// One JSON request to the running Service of the home (for the CLI commands that use its API).
pub(crate) fn service_json(
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let port = service_port().map_err(|r| r.reason)?;
    exchange(port, method, path, body).map_err(|r| r.reason)
}

fn post_json(port: u16, path: &str, body: &Value) -> Result<Value, Refusal> {
    exchange(port, "POST", path, Some(body))
}

/// The Service's error object as a refusal: `<code>: <message>` and the object itself.
fn service_error(status: u16, error: &Value) -> Refusal {
    Refusal {
        reason: format!(
            "{} ({status}): {}",
            error["code"].as_str().unwrap_or("ERROR"),
            error["message"].as_str().unwrap_or_default()
        ),
        error: Some(compact_error(error)),
    }
}

/// An error object without the empty lists and zero counts a refusal before the stream
/// carries.
fn compact_error(error: &Value) -> Value {
    let mut error = error.clone();
    if let Value::Object(map) = &mut error {
        map.retain(|_, v| !matches!(v, Value::Array(a) if a.is_empty()) && *v != json!(0));
    }
    error
}

/// `strategy_list`: the saved versions, the priced range and the Settings.
fn list(port: u16, id: Option<&str>, version: Option<u64>, brief: bool) -> Result<Value, Refusal> {
    let mut listed = exchange(port, "GET", "/api/strategies", None)?;
    let context = exchange(port, "GET", "/api/features/context", None)?;
    if let Some(id) = id {
        let mut one = saved(&listed, "strategy_list", id)?.clone();
        if let Some(version) = version {
            let kept = saved_version(&one, "strategy_list", id, Some(version))?.clone();
            one["versions"] = json!([kept]);
        }
        listed["strategies"] = json!([one]);
    }
    if brief {
        for versions in listed["strategies"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter_map(|strategy| strategy["versions"].as_array_mut())
        {
            for version in versions {
                if let Value::Object(fields) = version {
                    fields.remove("script");
                }
            }
        }
    }
    let mut answer = json!({
        "strategies": listed["strategies"],
        "data": {
            "first": context["context"]["first"],
            "last": context["context"]["last"],
            "buyable_from": qrp_dsl::unit_rule_start().to_string(),
            "synthetic": context["demo"],
        },
        "settings": context["settings"],
    });
    // Which currency pairs hold bars, and from when to when (旧番号 1923): the currency queries
    // are written over a pair and a period the Data Plane holds, and a pair with no bar is
    // answered with no trade. A read that fails leaves the list out; the stock data above
    // does not wait on it.
    if let Ok(pairs) = exchange(port, "GET", "/api/fx/pairs", None) {
        answer["fx_pairs"] = fx_pairs_of(&pairs);
    }
    Ok(answer)
}

/// `fx_pairs` of `strategy_list`: the pairs that hold bars, each with the Japan-time dates
/// of its first and last day bar and the number of day bars (`GET /api/fx/pairs`' `held`,
/// whose times are UTC milliseconds), and nothing else of it (no rate). The made-up pair,
/// while it is on, comes with `synthetic` and the name it is shown by. Empty when no pair
/// holds a bar.
pub(crate) fn fx_pairs_of(pairs: &Value) -> Value {
    let day = |ms: &Value| {
        ms.as_i64()
            .map(|ms| qrp_data::Date((ms + JST_MS).div_euclid(DAY_MS) as i32).to_string())
    };
    let rows = pairs["pairs"].as_array().map_or(&[][..], Vec::as_slice);
    Value::Array(
        rows.iter()
            .filter(|row| row["held"].is_object())
            .map(|row| {
                let mut out = json!({
                    "pair": row["pair"],
                    "first_day": day(&row["held"]["first_day"]),
                    "last_day": day(&row["held"]["last_day"]),
                    "days": row["held"]["days"],
                });
                if row["synthetic"] == true {
                    out["synthetic"] = json!(true);
                    out["shown_as"] = row["shown_as"].clone();
                }
                out
            })
            .collect(),
    )
}

/// The saved Strategy `id` of a list, or a refusal that names the saved ones.
fn saved<'a>(listed: &'a Value, name: &str, id: &str) -> Result<&'a Value, Refusal> {
    let strategies = listed["strategies"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    strategies
        .iter()
        .find(|strategy| strategy["strategy_id"] == id)
        .ok_or_else(|| {
            let ids: Vec<&str> = strategies
                .iter()
                .filter_map(|strategy| strategy["strategy_id"].as_str())
                .take(20)
                .collect();
            Refusal::new(format!(
                "{name}: no saved Strategy {id}; saved: {}",
                if ids.is_empty() {
                    "none".to_owned()
                } else {
                    ids.join(", ")
                }
            ))
        })
}

/// The version of a saved Strategy (none: the latest shown one, else the last), or a refusal
/// that names its versions.
fn saved_version<'a>(
    strategy: &'a Value,
    name: &str,
    id: &str,
    version: Option<u64>,
) -> Result<&'a Value, Refusal> {
    let versions = strategy["versions"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let found = match version {
        Some(version) => versions.iter().find(|v| v["version"] == version),
        None => versions
            .iter()
            .rev()
            .find(|v| v["hidden"] != json!(true))
            .or(versions.last()),
    };
    found.ok_or_else(|| {
        let numbers: Vec<String> = versions
            .iter()
            .filter_map(|v| v["version"].as_u64())
            .map(|n| n.to_string())
            .collect();
        Refusal::new(format!(
            "{name}: {id} has no such version; saved versions: {}",
            if numbers.is_empty() {
                "none".to_owned()
            } else {
                numbers.join(", ")
            }
        ))
    })
}

/// The most lines a script of `strategy_diff` may have (the table of the comparison holds
/// lines × lines cells of two bytes: 2MB at most, dropped when the call ends).
const DIFF_LINES: usize = 1_000;

/// `strategy_diff`: the lines and the parameters a changed definition changes against a saved version.
fn diff(port: u16, new: &Value, id: &str, version: Option<u64>) -> Result<Value, Refusal> {
    let listed = exchange(port, "GET", "/api/strategies", None)?;
    let strategy = saved(&listed, "strategy_diff", id)?;
    let old = saved_version(strategy, "strategy_diff", id, version)?;
    let script = |definition: &Value| definition["script"].as_str().unwrap_or_default().to_owned();
    let (before, after) = (script(old), script(new));
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    if a.len() > DIFF_LINES || b.len() > DIFF_LINES {
        return Err(Refusal::new(format!(
            "strategy_diff: a script has more than {DIFF_LINES} lines ({} and {})",
            a.len(),
            b.len()
        )));
    }
    let steps = line_steps(&a, &b);
    let count = |sign: char| steps.iter().filter(|(s, _)| *s == sign).count();
    // The declared parameters of both; a definition that does not check declares none.
    let declared = |definition: &Value| -> Vec<Value> {
        post_json(port, "/api/strategies/analyze", definition)
            .ok()
            .and_then(|analysis| analysis["parameters"].as_array().cloned())
            .unwrap_or_default()
    };
    let (was, is) = (declared(&json!({"script": before})), declared(new));
    let named = |list: &[Value], name: &Value| list.iter().find(|p| &p["name"] == name).cloned();
    let added: Vec<&Value> = is
        .iter()
        .filter(|p| named(&was, &p["name"]).is_none())
        .collect();
    let removed: Vec<&Value> = was
        .iter()
        .filter(|p| named(&is, &p["name"]).is_none())
        .collect();
    let changed: Vec<Value> = is
        .iter()
        .filter_map(|p| {
            let before = named(&was, &p["name"])?;
            (before != *p).then(|| json!({"name": p["name"], "before": before, "after": p}))
        })
        .collect();
    Ok(json!({
        "against": {"strategy_id": id, "version": old["version"], "name": old["name"]},
        "same": before == after,
        "removed": count('-'),
        "added": count('+'),
        "diff": unified(&steps),
        "parameters": {"added": added, "removed": removed, "changed": changed},
    }))
}

/// The lines of `a` and `b` in order, each kept (' '), only in `a` ('-') or only in `b` ('+'):
/// a longest common subsequence of the lines.
fn line_steps<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(char, &'a str)> {
    let width = b.len() + 1;
    // lengths[i * width + j]: the longest common subsequence of a[i..] and b[j..].
    let mut lengths = vec![0u16; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lengths[i * width + j] = if a[i] == b[j] {
                lengths[(i + 1) * width + j + 1] + 1
            } else {
                lengths[(i + 1) * width + j].max(lengths[i * width + j + 1])
            };
        }
    }
    let mut steps = Vec::with_capacity(a.len().max(b.len()));
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            steps.push((' ', a[i]));
            (i, j) = (i + 1, j + 1);
        } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
            steps.push(('-', a[i]));
            i += 1;
        } else {
            steps.push(('+', b[j]));
            j += 1;
        }
    }
    steps.extend(a[i..].iter().map(|line| ('-', *line)));
    steps.extend(b[j..].iter().map(|line| ('+', *line)));
    steps
}

/// The changed lines with two lines around each change, a `@@ -line +line @@` before each run.
fn unified(steps: &[(char, &str)]) -> String {
    const AROUND: usize = 2;
    let shown: Vec<bool> = (0..steps.len())
        .map(|at| {
            let (from, to) = (
                at.saturating_sub(AROUND),
                (at + AROUND + 1).min(steps.len()),
            );
            steps[from..to].iter().any(|(sign, _)| *sign != ' ')
        })
        .collect();
    let mut out = String::new();
    let (mut old, mut new) = (1, 1);
    for (at, (sign, line)) in steps.iter().enumerate() {
        if shown[at] {
            if at == 0 || !shown[at - 1] {
                out.push_str(&format!("@@ -{old} +{new} @@\n"));
            }
            out.push(*sign);
            out.push_str(line);
            out.push('\n');
        }
        old += usize::from(*sign != '+');
        new += usize::from(*sign != '-');
    }
    out
}

/// The diagnostics with one of each code, message and place: the first stays as it is, and
/// the roles of the others that read the same mistake go to its `also_in`. A diagnostic
/// whose message names near fields goes without `known_fields` (every field of the alias,
/// which the screen keeps for its own use): the near names lead, and `help` has the list.
fn once(diagnostics: &[Value]) -> Vec<Value> {
    let same = |a: &Value, b: &Value| {
        a["code"] == b["code"] && a["message"] == b["message"] && a["span"] == b["span"]
    };
    let mut kept: Vec<Value> = Vec::new();
    for diagnostic in diagnostics {
        match kept.iter_mut().find(|k| same(k, diagnostic)) {
            Some(first) => {
                if diagnostic["role"] != first["role"] && !diagnostic["role"].is_null() {
                    match first["also_in"].as_array_mut() {
                        Some(roles) => {
                            if !roles.contains(&diagnostic["role"]) {
                                roles.push(diagnostic["role"].clone());
                            }
                        }
                        None => first["also_in"] = json!([diagnostic["role"]]),
                    }
                }
            }
            None => {
                let mut first = diagnostic.clone();
                if let Value::Object(fields) = &mut first
                    && fields["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("近い名前: "))
                {
                    fields.remove("known_fields");
                }
                kept.push(first);
            }
        }
    }
    kept
}

/// A diagnostic with the line and the column (from 1) of its span's start, and that line.
fn placed(mut diagnostic: Value, script: &str) -> Value {
    let Some(start) = diagnostic["span"]["start"].as_u64() else {
        return diagnostic;
    };
    let before: String = script.chars().take(start as usize).collect();
    let line = before.matches('\n').count();
    let column = before.chars().rev().take_while(|c| *c != '\n').count();
    diagnostic["line"] = json!(line + 1);
    diagnostic["column"] = json!(column + 1);
    if let Some(text) = script.lines().nth(line) {
        diagnostic["line_text"] = json!(text.chars().take(200).collect::<String>());
    }
    diagnostic
}

/// `feature_list`: the saved Features and how a Strategy or QQL expression calls them.
fn features(port: u16) -> Result<Value, Refusal> {
    let listed = exchange(port, "GET", "/api/features", None)?;
    let help = exchange(port, "GET", "/api/features/help", None)?;
    let callable = help["features"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for feature in listed["features"].as_array().into_iter().flatten() {
        let versions = feature["versions"].as_array().cloned().unwrap_or_default();
        let Some(latest) = versions
            .iter()
            .rev()
            .find(|v| v["hidden"] != json!(true))
            .or(versions.last())
        else {
            continue;
        };
        let name = latest["name"].as_str().unwrap_or_default();
        let id = latest["feature_id"].as_str().unwrap_or_default();
        let entry = callable.iter().find(|c| c["feature_id"] == json!(id));
        let mut row = json!({
            "name": name,
            "latest_version": latest["version"],
            "description": latest["description"],
            "purpose": latest["purpose"],
            "source": latest["source"],
            "versions": versions.iter().map(|v| json!({
                "version": v["version"], "hidden": v["hidden"], "saved_at": v["saved_at"],
            })).collect::<Vec<_>>(),
            "callable": entry.is_some(),
        });
        match entry {
            Some(c) => {
                let aliases = c["inputs"].as_array().into_iter().flatten().map(|i| {
                    strategy_alias(i["interface_id"].as_str().unwrap_or_default()).to_owned()
                });
                let params = c["parameters"].as_array().into_iter().flatten().map(|p| {
                    format!(
                        "{}={}",
                        p["name"].as_str().unwrap_or_default(),
                        p["default"]
                    )
                });
                row["call"] = json!(format!(
                    "{name}({})",
                    aliases.chain(params).collect::<Vec<_>>().join(", ")
                ));
                row["inputs"] = c["inputs"].clone();
                row["parameters"] = c["parameters"].clone();
                row["output"] = c["output"].clone();
            }
            None => {
                row["why_not"] = json!(
                    "The name is not a plain identifier (letters, digits, _), another Feature has it, or the latest shown version does not check; save a version with a plain, unique name on the 分析指標 screen."
                );
            }
        }
        out.push(row);
    }
    Ok(json!({ "features": out, "call_syntax": CALL_SYNTAX }))
}

/// `strategy_check`: the analysis without the editor's outlines and draft.
fn check(port: u16, definition: Value, help: bool) -> Result<Value, Refusal> {
    let analysis = post_json(port, "/api/strategies/analyze", &definition)?;
    let script = definition["script"].as_str().unwrap_or_default();
    // One mistake read through two roles (a variable both use) comes twice with the same
    // code, message and place: it is told once.
    let diagnostics: Vec<Value> = once(
        analysis["diagnostics"]
            .as_array()
            .map_or(&[][..], Vec::as_slice),
    )
    .into_iter()
    .map(|diagnostic| placed(diagnostic, script))
    .collect();
    let mut checked = json!({
        "diagnostics": diagnostics,
        "parameters": analysis["parameters"],
        "imports": analysis["imports"].as_array().map(|imports| imports.iter().map(|i| json!({
            "alias": i["alias"], "asset_id": i["asset_id"], "primary": i["primary"],
        })).collect::<Vec<_>>()),
        "entry_threshold": analysis["entry_threshold"],
    });
    if help {
        checked["help"] = dsl_help();
    }
    Ok(checked)
}

/// `strategy_save`: appends the version, then reads the saved definition's parameters.
fn save(port: u16, body: Value) -> Result<Value, Refusal> {
    let saved = post_json(port, "/api/strategies", &body)?;
    let mut definition = body;
    if let Value::Object(map) = &mut definition {
        for key in ["name", "description", "strategy_id", "human_confirmed"] {
            map.remove(key);
        }
    }
    // The version is saved: a failed read of its parameters does not make the call fail.
    let parameters = post_json(port, "/api/strategies/analyze", &definition)
        .map_or(Value::Null, |analysis| analysis["parameters"].clone());
    Ok(json!({
        "strategy_id": saved["strategy_id"],
        "version": saved["version"],
        "parameters": parameters,
    }))
}

/// What `feature_save` / `part_save` save.
#[derive(Clone, Copy)]
enum Library {
    Feature,
    Part,
}

/// `feature_save` / `part_save`: the save the 分析指標・部品 screen asks for. The Service
/// compiles the source before it writes (`features::save`, `parts::save`), so a source that
/// does not compile saves nothing and the call fails with the diagnostic's code.
fn save_library(port: u16, kind: Library, body: &Value) -> Result<Value, Refusal> {
    let path = match kind {
        Library::Feature => "/api/features",
        Library::Part => "/api/parts",
    };
    post_json(port, path, body)
}

/// `strategy_delete`: refused while a currency pair is bound to the Strategy or a daily record
/// of its signals is on (the Service itself refuses one an operation of the daily batch uses),
/// then the delete the Strategy screen asks for.
fn delete(port: u16, id: &str) -> Result<Value, Refusal> {
    let names = |value: &Value| value["strategy"]["id"].as_str() == Some(id);
    let watch = exchange(port, "GET", "/api/fx/watch", None)?;
    let bound: Vec<&String> = watch["pairs"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, pair)| {
            pair["bindings"]
                .as_array()
                .is_some_and(|b| b.iter().any(names))
        })
        .map(|(pair, _)| pair)
        .collect();
    if !bound.is_empty() {
        let pairs: Vec<&str> = bound.iter().map(|pair| pair.as_str()).collect();
        return Err(Refusal::new(format!(
            "strategy_delete: {id} is bound to the currency pairs {} for signals; take the bindings off on the screen first",
            pairs.join(", ")
        )));
    }
    let daily = exchange(port, "GET", "/api/fx/daily", None)?;
    let on = daily["records"]
        .as_array()
        .is_some_and(|records| records.iter().any(|r| names(r) && r["on"] == true));
    if on {
        return Err(Refusal::new(format!(
            "strategy_delete: a daily record of the signals of {id} is on; turn it off on the screen first"
        )));
    }
    post_json(
        port,
        &format!("/api/strategies/{id}/delete"),
        &json!({"human_confirmed": true}),
    )
}

/// Previews whose details the Service keeps (the newest ones).
const KEPT_PREVIEWS: usize = 2;

/// `strategy_preview`: one run, or every parameter set as one sweep request (the Service
/// runs the sets in order and computes what they share once), the runs in order.
fn run_previews(port: u16, preview: &Preview) -> Result<Answer, Refusal> {
    let mut runs = Vec::new();
    // Per run: whether it took a kept preview's place.
    let mut took_place = Vec::new();
    let mut conditions = Value::Null;
    let mut failed = 0;
    let mut sweep = (preview.sets.len() > 1).then(|| Sweep::send(port, preview));
    for set in &preview.sets {
        let started = Instant::now();
        let outcome = match &mut sweep {
            Some(sweep) => sweep.next(),
            None => {
                let mut body = preview.base.clone();
                body.insert("parameters".into(), set.clone());
                run_preview(port, &Value::Object(body), preview.slippage_bps)
            }
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        took_place.push(match &outcome {
            Ok(_) => true,
            Err((_, started)) => *started,
        });
        let outcome = outcome.map_err(|(refusal, _)| refusal);
        match outcome {
            Ok((mut run, request)) => {
                if conditions.is_null() {
                    conditions = request;
                }
                run.insert("elapsed_ms".into(), json!(elapsed_ms));
                runs.push(Value::Object(run));
            }
            // Not an answer of the Service (it went away): later runs would fail the same way.
            Err(refusal) if refusal.error.is_none() && runs.is_empty() => return Err(refusal),
            Err(refusal) if refusal.error.is_none() => {
                failed += 1;
                runs.push(json!({
                    "parameters": set,
                    "error": {"message": refusal.reason},
                    "elapsed_ms": elapsed_ms,
                }));
                break;
            }
            // One run: its refusal is the call's.
            Err(refusal) if preview.sets.len() == 1 => return Err(refusal),
            Err(refusal) => {
                failed += 1;
                runs.push(json!({
                    "parameters": set,
                    "error": refusal.error,
                    "elapsed_ms": elapsed_ms,
                }));
            }
        }
    }
    // Only the 2 newest previews keep their details (strategies.rs): say which runs those are.
    let mut kept = 0;
    for (run, took) in runs.iter_mut().zip(&took_place).rev() {
        if let Some(map) = run.as_object_mut().filter(|m| m.contains_key("preview_id")) {
            map.insert("details_readable".into(), json!(kept < KEPT_PREVIEWS));
        }
        kept += usize::from(*took);
    }
    if let Value::Object(map) = &mut conditions {
        map.remove("parameters");
    }
    let is_error = failed == runs.len();
    let mut value = json!({"conditions": conditions, "runs": runs});
    let not_run = preview.sets.len() - runs.len();
    if not_run > 0 {
        value["not_run"] = json!(not_run);
    }
    // A sweep with a failed run (旧番号 1935): the runs' own `error` is far down the answer, so
    // the top says how many of the sets failed and which ones, with the code and message.
    let failures: Vec<Value> = runs
        .iter()
        .enumerate()
        .filter(|(_, run)| run.get("error").is_some())
        .map(|(index, run)| {
            json!({
                "run": index,
                "parameters": run["parameters"],
                "code": run["error"]["code"],
                "message": run["error"]["message"],
            })
        })
        .collect();
    if !failures.is_empty() {
        value["failed"] =
            json!({"count": failures.len(), "of": preview.sets.len(), "runs": failures});
    }
    Ok(Answer {
        value,
        is_error,
        image: None,
    })
}

/// Traded value, commission, tax and slippage of the fills, as the screen computes them
/// (strategy.md §1, costs.md §5: a fill's `cost` is its commission plus the tax withheld
/// (a refund is negative), the tax being its `tax`; slippage is the difference from the
/// open, a BUY price×s/(1+s), a SELL price×s/(1−s), s = bps/10,000).
#[derive(Default)]
struct Costs {
    traded: f64,
    commission: f64,
    tax: f64,
    slippage: f64,
}

impl Costs {
    fn add(&mut self, fill: &Value, s: f64) {
        let quantity = fill["quantity"].as_f64().unwrap_or(0.0);
        let value = quantity.abs() * fill["price"].as_f64().unwrap_or(0.0);
        self.traded += value;
        let tax = fill["tax"].as_f64().unwrap_or(0.0);
        self.tax += tax;
        self.commission += fill["cost"].as_f64().unwrap_or(0.0) - tax;
        self.slippage += if quantity > 0.0 {
            value * s / (1.0 + s)
        } else {
            value * s / (1.0 - s)
        };
    }
}

impl Refusal {
    fn copy(&self) -> Refusal {
        Refusal {
            reason: self.reason.clone(),
            error: self.error.clone(),
        }
    }
}

/// One request with `parameter_sets`, read set by set: the sets' events come in order,
/// each set's ending with its `complete` or `error`.
enum Sweep {
    Stream {
        reader: BufReader<TcpStream>,
        slippage_bps: f64,
    },
    /// The request was refused as a whole (every set the same way) or could not be sent.
    Refused(Refusal),
}

const PREVIEW_PATH: &str = "/api/strategies/preview";

impl Sweep {
    fn send(port: u16, preview: &Preview) -> Sweep {
        let mut body = preview.base.clone();
        body.insert("parameter_sets".into(), json!(preview.sets));
        match send(port, "POST", PREVIEW_PATH, Some(&Value::Object(body))) {
            Ok((200, reader)) => Sweep::Stream {
                reader,
                slippage_bps: preview.slippage_bps,
            },
            Ok((status, mut reader)) => {
                let mut text = String::new();
                let _ = reader.read_to_string(&mut text);
                Sweep::Refused(match serde_json::from_str::<Value>(&text) {
                    Ok(value) => service_error(status, &value["error"]),
                    Err(_) => Refusal::new(format!("POST {PREVIEW_PATH}: {status} {text}")),
                })
            }
            Err(refusal) => Sweep::Refused(refusal),
        }
    }

    /// The next set's outcome, as [`run_preview`] gives one run's.
    fn next(&mut self) -> Result<(Map<String, Value>, Value), (Refusal, bool)> {
        match self {
            Sweep::Refused(refusal) => Err((refusal.copy(), false)),
            Sweep::Stream {
                reader,
                slippage_bps,
            } => {
                let mut started = false;
                read_run(reader, *slippage_bps, &mut started).map_err(|r| (r, started))
            }
        }
    }
}

/// One Preview: the run's summary and the conditions the Service used. A refusal says
/// whether the run had started (it then took a kept preview's place, see `KEPT_PREVIEWS`).
fn run_preview(
    port: u16,
    body: &Value,
    slippage_bps: f64,
) -> Result<(Map<String, Value>, Value), (Refusal, bool)> {
    let mut started = false;
    run_preview_from(port, body, slippage_bps, &mut started).map_err(|r| (r, started))
}

fn run_preview_from(
    port: u16,
    body: &Value,
    slippage_bps: f64,
    started: &mut bool,
) -> Result<(Map<String, Value>, Value), Refusal> {
    let path = PREVIEW_PATH;
    let (status, mut reader) = send(port, "POST", path, Some(body))?;
    if status != 200 {
        let mut text = String::new();
        let _ = reader.read_to_string(&mut text);
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| Refusal::new(format!("POST {path}: {status} {text}")))?;
        return Err(service_error(status, &value["error"]));
    }
    read_run(&mut reader, slippage_bps, started)
}

/// Reads one run's events up to its `complete` or `error`.
fn read_run(
    reader: &mut BufReader<TcpStream>,
    slippage_bps: f64,
    started: &mut bool,
) -> Result<(Map<String, Value>, Value), Refusal> {
    let path = PREVIEW_PATH;
    let s = slippage_bps / 10_000.0;
    let mut costs = Costs::default();
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| Refusal::new(format!("POST {path}: {e}")))?;
        if read == 0 {
            return Err(Refusal::new(format!(
                "POST {path}: the Service closed the stream before the result (see logs/service.log)"
            )));
        }
        let event: Value = crate::exact_json::from_str(&line)
            .map_err(|_| Refusal::new(format!("POST {path}: malformed event {line}")))?;
        match event["event"].as_str() {
            Some("started") => *started = true,
            Some("day") => {
                for fill in event["fills"].as_array().into_iter().flatten() {
                    costs.add(fill, s);
                }
            }
            Some("complete") => return Ok(summary(&event, &costs)),
            Some("error") => {
                let status = event["status"].as_u64().unwrap_or(400) as u16;
                return Err(service_error(status, &event["error"]));
            }
            _ => {}
        }
    }
}

/// The compact summary of a `complete` event: no equity curve or trade dates.
fn summary(complete: &Value, costs: &Costs) -> (Map<String, Value>, Value) {
    let result = &complete["result"];
    let mut run = Map::new();
    run.insert("preview_id".into(), complete["preview_id"].clone());
    run.insert(
        "parameters".into(),
        complete["request"]["parameters"].clone(),
    );
    for key in [
        "final_equity",
        "final_cash",
        "total_return",
        "maximum_drawdown",
        "maximum_drawdown_peak",
        "maximum_drawdown_trough",
        "drawdowns",
        "years",
    ] {
        run.insert(key.into(), result[key].clone());
    }
    run.insert(
        "taxes_paid".into(),
        json!(round(result["taxes_paid"].as_f64().unwrap_or(0.0))),
    );
    run.insert("fills".into(), complete["counts"]["fills"].clone());
    run.insert("orders".into(), complete["counts"]["orders"].clone());
    run.insert("decisions".into(), complete["decisions"].clone());
    run.insert("open_positions".into(), complete["open_positions"].clone());
    run.insert(
        "unquoted_holdings".into(),
        json!(complete["unquoted_holdings"].as_array().map_or(0, Vec::len)),
    );
    run.insert(
        "unknown_cells".into(),
        json!(complete["unknown_cells"].as_array().map_or(0, Vec::len)),
    );
    run.insert(
        "settlements".into(),
        json!(complete["settlements"].as_array().map_or(0, Vec::len)),
    );
    run.insert(
        "fractional_adjustments".into(),
        json!(
            complete["fractional_adjustments"]
                .as_array()
                .map_or(0, Vec::len)
        ),
    );
    run.insert(
        "costs".into(),
        json!({
            "traded": round(costs.traded),
            "commission": round(costs.commission),
            "slippage": round(costs.slippage),
            "tax": round(costs.tax),
        }),
    );
    // The tax option the run applied (the Settings'), so that runs with and without the
    // withholding are not compared by mistake.
    run.insert(
        "withholding_tax".into(),
        complete["request"]["withholding_tax"].clone(),
    );
    run.insert("total_days".into(), complete["total_days"].clone());
    run.insert("decision_start".into(), complete["decision_start"].clone());
    run.insert("decision_end".into(), complete["decision_end"].clone());
    (run, complete["request"].clone())
}

/// Yen to 2 decimals: sums of float fills carry noise below a sen.
fn round(yen: f64) -> f64 {
    (yen * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    /// What a `qql_run` answer says was asked: the few keys that say what its numbers are of,
    /// as the query wrote them, and nothing it did not write.
    #[test]
    fn what_was_asked_is_a_few_keys_of_the_query_as_written() {
        let query = json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-03-18", "to": "2024-03-20", "universe": null,
            "long": {"entry": "m.close >= lag(m.close, 1)", "max_bars": 2},
        });
        assert_eq!(
            asked_of(&query),
            json!({"kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
                   "from": "2024-03-18", "to": "2024-03-20"})
        );
        // Nothing is made up: a query with no period has none, and an empty one has nothing.
        assert_eq!(
            asked_of(&json!({"kind": "search"})),
            json!({"kind": "search"})
        );
        assert_eq!(asked_of(&json!({})), json!({}));
        // A long value is not copied: the key says where the whole is.
        let long = "x".repeat(ASKED_VALUE_MOST);
        let asked = asked_of(&json!({"kind": "search", "universe": {"codes": long}}));
        assert_eq!(asked["kind"], "search");
        assert!(
            asked["universe"].as_str().unwrap().contains("run_page"),
            "{asked}"
        );
        // The query's other keys (the script, the columns, the filter) are not among them.
        let asked = asked_of(
            &json!({"kind": "search", "let": {"a": "1"}, "where": "true",
            "agg": {"n": "count()"}, "measure": {"x": "fwd(1)"}}),
        );
        assert_eq!(asked, json!({"kind": "search"}));
    }

    /// The pairs `strategy_list` names are those that hold bars, with the dates (Japan time)
    /// of their first and last day bar.
    #[test]
    fn the_pairs_with_bars_are_listed_with_their_dates() {
        // 2024-03-17 21:00 UTC is 06:00 on 2024-03-18 in Japan (the day bar's start).
        let first = 1_710_709_200_000_i64;
        let pairs = json!({"pairs": [
            {"pair": "USD_JPY", "pip_size": 0.01,
             "held": {"first_day": first, "last_day": first + 86_400_000 * 2, "days": 3},
             "last": {"t": 1, "bid": 150.1, "ask": 150.2}},
            {"pair": "EUR_JPY", "pip_size": 0.01, "held": null},
            {"pair": "XTS_JPY", "pip_size": 0.01, "synthetic": true, "shown_as": "DIG/JPY",
             "held": {"first_day": first, "last_day": first, "days": 1}},
        ]});
        assert_eq!(
            fx_pairs_of(&pairs),
            json!([
                {"pair": "USD_JPY", "first_day": "2024-03-18", "last_day": "2024-03-20", "days": 3},
                {"pair": "XTS_JPY", "first_day": "2024-03-18", "last_day": "2024-03-18", "days": 1,
                 "synthetic": true, "shown_as": "DIG/JPY"},
            ])
        );
        assert_eq!(fx_pairs_of(&json!({"pairs": []})), json!([]));
        assert_eq!(fx_pairs_of(&json!(null)), json!([]));
    }

    /// The units a `search` answer states: only the aggregate columns whose unit follows from
    /// what the query wrote.
    #[test]
    fn a_search_names_the_unit_of_the_columns_it_is_sure_of() {
        let query = json!({
            "kind": "search",
            "let": {"r5": "pct_change(s.adj_close, 5)"},
            "measure": {"xr": "fwd_excess(3)", "yr": "fwd_return(5)", "odd": "fwd_return(5) * 2"},
            "group_by": ["bucket(r5, 2)"],
            "agg": {"n": "count()", "q": "daily_mean(xr)", "ic": "rank_corr(r5, xr)",
                    "t": "t_nonoverlap(daily_mean(xr), 3)", "w": "win(yr)", "d": "days()",
                    "m": "median(yr)", "sd": "std(yr)", "x": "mean(odd)", "r": "mean(r5)",
                    "s": "sum(yr)", "unlisted": "count()"},
        });
        let columns = json!([
            "bucket(r5, 2)",
            "n",
            "q",
            "ic",
            "t",
            "w",
            "d",
            "m",
            "sd",
            "x",
            "r",
            "s"
        ]);
        assert_eq!(
            column_units_of(&query, &columns),
            Some(
                json!({"n": "count", "q": "return_fraction", "ic": "correlation",
                        "t": "t_value", "w": "share_0_to_1", "d": "count",
                        "m": "return_fraction", "sd": "return_fraction"})
            )
        );
        // Not a search, no `agg`, or no column named: nothing is said.
        assert_eq!(
            column_units_of(&json!({"kind": "portfolio"}), &columns),
            None
        );
        assert_eq!(column_units_of(&json!({"kind": "search"}), &columns), None);
        assert_eq!(column_units_of(&query, &json!(["x"])), None);
        assert_eq!(column_units_of(&query, &json!(null)), None);
        // An `fx_trial`'s trade columns are fixed: the ones the spec states a unit for.
        let trade = json!([
            "entry_time",
            "side",
            "entry_price",
            "exit_time",
            "exit_price",
            "reason",
            "bars",
            "return",
            "pips",
            "best_pips",
            "best_bar",
            "worst_pips",
            "worst_bar",
            "entry_spread_pips",
            "exit_spread_pips",
            "after_entry_5_pips",
            "captured",
            "stop_price",
        ]);
        assert_eq!(
            column_units_of(&json!({"kind": "fx_trial"}), &trade),
            Some(json!({
                "entry_time": "time_japan", "entry_price": "price", "exit_time": "time_japan",
                "exit_price": "price", "bars": "bars", "return": "return_fraction",
                "pips": "pips", "best_pips": "pips", "best_bar": "bar_number",
                "worst_pips": "pips", "worst_bar": "bar_number", "entry_spread_pips": "pips",
                "exit_spread_pips": "pips", "after_entry_5_pips": "pips", "stop_price": "price",
            }))
        );
        // `side` and `reason` are names; `captured` has no stated unit here: not named.
        assert_eq!(
            column_units_of(&json!({"kind": "fx_trial"}), &json!(["side", "reason"])),
            None
        );
        // The default kind is a search.
        let plain = json!({"measure": {"xr": "fwd_return(1)"}, "agg": {"q": "mean(xr)"}});
        assert_eq!(
            column_units_of(&plain, &json!(["q"])),
            Some(json!({"q": "return_fraction"}))
        );
    }

    /// The number the Service wrote is the number the tool hands on, to the last bit: every
    /// tool but the handbook reads the Service's answer with `exchange`, so a value the reader
    /// rounds differently from `str::parse::<f64>` (serde_json's fast path without
    /// `float_roundtrip`, 1 ulp for about one number in ten of 17 digits) makes a tool's rows
    /// differ from the HTTP ones in the last digit.
    #[test]
    fn a_number_of_the_services_answer_is_read_to_the_last_bit() {
        use std::io::{Read, Write};
        let mut state = 88172645463325252u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let texts: Vec<String> = (0..20_000)
            .map(|_| {
                let f = (next() >> 11) as f64 / (1u64 << 53) as f64 * 1000.0 - 300.0;
                Value::from(f * 1.0000000137).to_string()
            })
            .collect();
        let body = format!("{{\"rows\":[{}]}}", texts.join(","));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = body.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // The request is read to its end, or closing with a byte unread resets the connection.
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{served}",
                served.len()
            )
            .unwrap();
        });
        let answer =
            super::exchange(port, "GET", "/api/x", None).unwrap_or_else(|r| panic!("{}", r.reason));
        server.join().unwrap();
        let rows = answer["rows"].as_array().unwrap();
        assert_eq!(rows.len(), texts.len());
        let wrong = rows
            .iter()
            .zip(&texts)
            .filter(|(read, text)| {
                read.as_f64().unwrap().to_bits() != text.parse::<f64>().unwrap().to_bits()
            })
            .count();
        assert_eq!(wrong, 0, "of {} numbers", texts.len());
    }

    use super::*;

    /// A tool's description stays short enough to send with every request, and the grammar
    /// that left `qql_run`'s is what `qql_examples` returns for the kind.
    #[test]
    fn the_descriptions_are_short_and_a_kinds_grammar_is_its_reference() {
        for tool in &TOOLS {
            let chars = tool.description.chars().count();
            assert!(chars <= 4_000, "{}: {chars} characters", tool.name);
        }
        for kind in EXAMPLE_KINDS {
            let examples = qql_examples(Some(kind));
            match crate::qql_reference::of(kind) {
                Some(reference) => assert_eq!(examples["reference"], reference, "{kind}"),
                None => assert!(
                    examples.get("reference").is_none() && examples["fx_notes"].is_string(),
                    "{kind}"
                ),
            }
        }
        assert!(qql_examples(None).get("reference").is_none());
        for (kind, needles) in [
            ("search", ["fwd_return(h)", "t_nonoverlap", "QQL_LOOKAHEAD"]),
            (
                "portfolio",
                ["QQL_SETTINGS_REQUIRED", "`vary`", "`deflate: true`"],
            ),
            (
                "instruments",
                ["`trade_list`", "`trade_stats`", "`reentry`"],
            ),
        ] {
            let reference = crate::qql_reference::of(kind).unwrap();
            for needle in needles {
                assert!(reference.contains(needle), "{kind}: {needle}");
            }
        }
    }

    /// What `qql_sweep` asks of the Service: the path, the method and the body of each action, and
    /// what it refuses before asking (a page is small by default, an id is only an id).
    #[test]
    fn qql_sweep_asks_the_services_sweep_routes_and_refuses_what_is_not_an_id_or_a_page() {
        let call =
            |arguments: Value| super::Call::parse("qql_sweep", arguments.as_object().unwrap());
        let sweep =
            |arguments: Value| match call(arguments).unwrap_or_else(|r| panic!("{}", r.reason)) {
                super::Call::Sweep(method, path, body) => (method, path, body),
                _ => panic!("not a sweep call"),
            };
        let query = json!({"kind": "fx_trial_vary"});
        assert_eq!(
            sweep(json!({"action": "start", "query": query})),
            (
                "POST",
                "/api/qql/sweeps".to_owned(),
                Some(json!({"query": {"kind": "fx_trial_vary"}}))
            )
        );
        assert_eq!(
            sweep(json!({"action": "status"})),
            ("GET", "/api/qql/sweeps".to_owned(), None)
        );
        let id = "1a2b3c4d-7";
        assert_eq!(
            sweep(json!({"action": "status", "sweep": id})),
            ("GET", format!("/api/qql/sweeps/{id}"), None)
        );
        // A page is 20 rows unless asked; the order is a column and a direction.
        assert_eq!(
            sweep(json!({"action": "rows", "sweep": id})).1,
            format!("/api/qql/sweeps/{id}/rows?limit=20")
        );
        assert_eq!(
            sweep(json!({"action": "rows", "sweep": id, "offset": 40, "limit": 200, "order_by": "mean_bars desc"})).1,
            format!("/api/qql/sweeps/{id}/rows?offset=40&limit=200&order_by=mean_bars%20desc")
        );
        for action in ["cancel", "resume", "delete"] {
            assert_eq!(
                sweep(json!({"action": action, "sweep": id})),
                (
                    "POST",
                    format!("/api/qql/sweeps/{id}/{action}"),
                    Some(json!({}))
                )
            );
        }
        // Refused here, before the Service is asked.
        for (arguments, said) in [
            (json!({}), "needs `action`"),
            (json!({"action": "start"}), "needs `query`"),
            (json!({"action": "start", "query": 1}), "must be an object"),
            (
                json!({"action": "start", "query": {}, "sweep": id}),
                "not for `start`",
            ),
            (json!({"action": "rows"}), "needs `sweep`"),
            (json!({"action": "cancel"}), "needs `sweep`"),
            (
                json!({"action": "rows", "sweep": "../jobs"}),
                "start's answer",
            ),
            (json!({"action": "rows", "sweep": "1"}), "start's answer"),
            (
                json!({"action": "rows", "sweep": id, "limit": 201}),
                "from 1 to 200",
            ),
            (
                json!({"action": "rows", "sweep": id, "limit": 0}),
                "from 1 to 200",
            ),
            (
                json!({"action": "rows", "sweep": id, "offset": -1}),
                "`offset`",
            ),
            (
                json!({"action": "rows", "sweep": id, "order_by": "a b c"}),
                "`order_by`",
            ),
            (
                json!({"action": "rows", "sweep": id, "order_by": "a&b=1"}),
                "`order_by`",
            ),
            (
                json!({"action": "rows", "sweep": id, "order_by": "mean_bars sideways"}),
                "`order_by`",
            ),
            (
                json!({"action": "rows", "sweep": id, "query": {}}),
                "not for `rows`",
            ),
            (json!({"action": "stop", "sweep": id}), "`action` is"),
            (json!({"action": "status", "job": 1}), "job"),
        ] {
            let refused = call(arguments.clone())
                .err()
                .unwrap_or_else(|| panic!("{arguments}"));
            assert!(
                refused.reason.contains(said),
                "{arguments}: {}",
                refused.reason
            );
        }
    }

    /// A long description is in one place: a client reads every tool's schema with every
    /// request, so a text repeated in several schemas is sent several times.
    #[test]
    fn no_long_description_is_in_two_schemas() {
        fn collect(tool: &str, value: &Value, seen: &mut Vec<(String, String)>) {
            match value {
                Value::Object(map) => {
                    if let Some(Value::String(text)) = map.get("description")
                        && text.chars().count() >= 200
                    {
                        seen.push((tool.to_owned(), text.clone()));
                    }
                    for inner in map.values() {
                        collect(tool, inner, seen);
                    }
                }
                Value::Array(items) => {
                    for inner in items {
                        collect(tool, inner, seen);
                    }
                }
                _ => {}
            }
        }
        let mut seen = Vec::new();
        for tool in &TOOLS {
            seen.push((tool.name.to_owned(), tool.description.to_owned()));
            collect(tool.name, &(tool.schema)(), &mut seen);
        }
        for (index, (tool, text)) in seen.iter().enumerate() {
            for (other, same) in &seen[..index] {
                assert!(
                    text != same,
                    "{tool} and {other} carry the same description: {}",
                    text.chars().take(60).collect::<String>()
                );
            }
        }
        let check = check_schema();
        assert!(
            check["properties"]["definition"]["properties"]["script"]["description"]
                .as_str()
                .unwrap()
                .contains("one statement per line")
        );
    }

    /// The texts a client reads name nothing it cannot open: the specification is not in the
    /// distribution, the handbook is (`handbook_read`).
    #[test]
    fn no_description_points_at_a_file_of_the_repository() {
        fn collect(value: &Value, texts: &mut Vec<String>) {
            match value {
                Value::Object(map) => {
                    for (key, inner) in map {
                        match inner {
                            Value::String(text) if key == "description" => {
                                texts.push(text.clone());
                            }
                            _ => collect(inner, texts),
                        }
                    }
                }
                Value::Array(items) => items.iter().for_each(|inner| collect(inner, texts)),
                _ => {}
            }
        }
        fn strings(value: &Value, texts: &mut Vec<String>) {
            match value {
                Value::String(text) => texts.push(text.clone()),
                Value::Object(map) => map.values().for_each(|inner| strings(inner, texts)),
                Value::Array(items) => items.iter().for_each(|inner| strings(inner, texts)),
                _ => {}
            }
        }
        // What qql_examples answers is read the same way: every text of it.
        let mut answers = Vec::new();
        strings(&qql_examples(None), &mut answers);
        for kind in EXAMPLE_KINDS {
            strings(&qql_examples(Some(kind)), &mut answers);
        }
        for text in &answers {
            assert!(
                !text.contains("crates/") && !text.contains("docs/spec"),
                "qql_examples: {}",
                text.chars().take(80).collect::<String>()
            );
        }
        for tool in &TOOLS {
            let mut texts = vec![tool.description.to_owned()];
            collect(&(tool.schema)(), &mut texts);
            for text in texts {
                for name in [
                    "docs/spec",
                    "costs.md",
                    "data.md",
                    "dsl.md",
                    "feature.md",
                    "known-limits.md",
                    "operations.md",
                    "population.md",
                    "provider.md",
                    "qql.md",
                    "runtime.md",
                    "strategy.md",
                    "time.md",
                    "trading.md",
                ] {
                    assert!(!text.contains(name), "{}: {name}", tool.name);
                }
            }
        }
    }

    /// With the data's range at hand the examples end at its last day, keep their lengths and
    /// begin no earlier than its first plus the look-back they read; the currency examples are left.
    #[test]
    fn the_examples_periods_are_moved_to_the_data_at_hand() {
        let written = qql_examples(None);
        let mut placed = written.clone();
        place_examples(
            &mut placed,
            &json!({"first": "2024-01-04", "last": "2025-03-31"}),
        );
        assert_eq!(placed["data"]["last"], "2025-03-31");
        let day = |value: &Value| qrp_data::Date::parse(value.as_str().unwrap()).unwrap();
        let mut moved = 0;
        for (written_example, placed_example) in written["examples"]
            .as_array()
            .unwrap()
            .iter()
            .zip(placed["examples"].as_array().unwrap())
        {
            let (before, after) = (&written_example["query"], &placed_example["query"]);
            if before["period"].is_null() {
                assert_eq!(before, after);
                continue;
            }
            moved += 1;
            assert_eq!(after["period"]["to"], "2025-03-31");
            let from = day(&after["period"]["from"]);
            let length = day(&before["period"]["to"]).0 - day(&before["period"]["from"]).0;
            // The floor: the data's first day plus the days the example reads before its period.
            let history = written_example["history_days"].as_i64().unwrap_or(0) as i32;
            assert!(
                from.0 == day(&after["period"]["to"]).0 - length
                    || from.0 == day(&json!("2024-01-04")).0 + history
                    // Data shorter than what the example reads: from its first day, and says so.
                    || (from.0 == day(&json!("2024-01-04")).0 && placed_example["placed"].is_string()),
                "{}",
                written_example["name"]
            );
            if !before["split"]["at"].is_null() {
                let at = day(&after["split"]["at"]);
                assert!(from < at && at <= day(&after["period"]["to"]));
            }
        }
        assert!(moved >= 20);
        // What is tied to the period moves with it: a `start="…"` in an expression is not
        // before the data's first day, and a window the period cannot hold is shortened.
        let text = placed.to_string();
        assert!(!text.contains("start=\\\"2024-01-02"), "{text}");
        let windows = placed["examples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "portfolio_windows")
            .unwrap();
        assert!(windows["query"]["windows"]["sessions"].as_u64().unwrap() < 245);
        assert!(
            windows["placed"]
                .as_str()
                .unwrap()
                .contains("windows.sessions shortened")
        );
        // Data too short for the look-back: the floor is the first day.
        let mut short = written.clone();
        place_examples(
            &mut short,
            &json!({"first": "2025-01-06", "last": "2025-06-30"}),
        );
        assert!(short["examples"].as_array().unwrap().iter().all(|e| {
            e["query"]["period"].is_null()
                || e["query"]["period"]["from"].as_str().unwrap() >= "2025-01-06"
        }));
        assert!(short["examples"][0]["query"]["period"]["from"] == "2025-01-06");
        // Nothing to place by: the answer is the written one.
        let mut same = written.clone();
        place_examples(&mut same, &json!({"first": null, "last": null}));
        assert_eq!(same, written);
    }

    /// `GET /api/fx/pairs` rows of the pairs that hold bars: `(pair, first day, last day)`.
    fn pairs_held(rows: &[(&str, &str, &str)]) -> Value {
        let ms = |day: &str| i64::from(qrp_data::Date::parse(day).unwrap().0) * 86_400_000;
        json!({"pairs": rows.iter().map(|(pair, first, last)| json!({
            "pair": pair, "pip_size": 0.01,
            "held": {"first_day": ms(first), "last_day": ms(last), "days": 1},
        })).collect::<Vec<_>>()})
    }

    /// While the demo is on, the currency examples the demo runs are placed on the days the pairs
    /// hold bars (the demo holds 31 days; the examples are written over three years of a real
    /// pair); the others are left and say why. A placed example still compiles.
    #[test]
    fn the_currency_examples_are_placed_on_the_days_the_pairs_hold() {
        let today = qrp_data::Date::parse("2026-12-28").unwrap();
        let pairs = pairs_held(&[
            ("USD_JPY", "2026-11-28", "2026-12-28"),
            ("EUR_USD", "2026-12-01", "2026-12-27"),
        ]);
        let written = qql_examples(None);
        let mut placed = written.clone();
        place_fx_examples(&mut placed, &pairs, today);
        let (mut moved, mut left) = (0, 0);
        for (before, after) in written["examples"]
            .as_array()
            .unwrap()
            .iter()
            .zip(placed["examples"].as_array().unwrap())
        {
            let name = before["name"].as_str().unwrap();
            let kind = before["kind"].as_str().unwrap();
            if !kind.starts_with("fx_") {
                assert_eq!(before, after, "{name}: a stock example is left");
                continue;
            }
            let (q, r) = (&after["query"], &before["query"]);
            if !DEMO_FX_KINDS.contains(&kind) {
                // fx_search and fx_trial_pairs: refused in the demo, so left for real data.
                left += 1;
                assert_eq!(q, r, "{name}");
                assert!(
                    after["placed"].as_str().unwrap().contains("DEMO_ACTIVE"),
                    "{name}"
                );
                continue;
            }
            moved += 1;
            // The day after the last day held, from the first day held (three years do not fit).
            assert_eq!(
                (&q["from"], &q["to"]),
                (&json!("2026-11-28"), &json!("2026-12-29")),
                "{name}"
            );
            assert!(
                after["placed"].as_str().unwrap().contains("31 days"),
                "{name}"
            );
            // Nothing else of the query moved but the frame of the two whose 200-bar average
            // does not fit 31 days of 4-hour bars, and it compiles as it did.
            let (mut a, mut b) = (q.clone(), r.clone());
            for query in [&mut a, &mut b] {
                query["from"] = Value::Null;
                query["to"] = Value::Null;
                query["frame"] = Value::Null;
            }
            assert_eq!(a, b, "{name}");
            let finer = DEMO_FINER_FRAME.contains(&name);
            assert_eq!(
                q["frame"],
                if finer {
                    json!("h1")
                } else {
                    r["frame"].clone()
                },
                "{name}"
            );
            assert_eq!(
                after["placed"]
                    .as_str()
                    .unwrap()
                    .contains("frame h1 instead of h4"),
                finer,
                "{name}"
            );
            if name == "fx_trial_rsi_pullback" {
                assert!(
                    after["purpose"].as_str().unwrap().contains("1-hour bars"),
                    "{name}"
                );
            }
            let compiled = match kind {
                "fx_trial" => crate::qql::fx_trial_query(std::path::Path::new("."), q).map(|_| ()),
                _ => qrp_qql::fx_trial_vary::compile(q).map(|_| ()),
            };
            compiled.unwrap_or_else(|e| panic!("{name}: {} {}", e.code, e.message));
        }
        assert_eq!((moved, left), (3, 2));
        // The pair a script names (`market(fx, asset = …)`) is found.
        assert_eq!(
            fx_pairs_named(&written["examples"][25]["query"]),
            ["USD_JPY"]
        );
        assert_eq!(placed["fx_data"], fx_pairs_of(&pairs));
        let rules = placed["rules"].as_str().unwrap();
        assert!(
            rules.contains("placed on the days the pairs hold bars")
                && !rules.contains("are not moved")
        );
        // Several pairs: the days all of them hold; the pairs the demo does not make are named.
        let mut vary = json!({"examples": [{"name": "x", "kind": "fx_trial_vary", "query": {
            "kind": "fx_trial_vary",
            "assets": ["gmo.fx.usdjpy.m1", "gmo.fx.eurusd.m1", "gmo.fx.audusd.m1"],
            "from": "2026-01-01", "to": "2026-01-11"}}], "rules": "r"});
        place_fx_examples(&mut vary, &pairs, today);
        let query = &vary["examples"][0]["query"];
        // 10 days written; the pairs share 12-01 to 12-27: the last 10 days of it.
        assert_eq!(
            (&query["from"], &query["to"]),
            (&json!("2026-12-18"), &json!("2026-12-28"))
        );
        let note = vary["examples"][0]["placed"].as_str().unwrap();
        assert!(
            note.contains("AUD_USD") && !note.contains("USD_JPY"),
            "{note}"
        );
        // No pair it names holds a bar: as written, and it says so.
        let mut none = json!({"examples": [{"name": "x", "kind": "fx_trial", "query": {
            "kind": "fx_trial", "asset": "gmo.fx.audusd.m1",
            "from": "2023-11-06", "to": "2026-11-28"}}]});
        place_fx_examples(&mut none, &pairs, today);
        assert_eq!(none["examples"][0]["query"]["from"], "2023-11-06");
        assert!(
            none["examples"][0]["placed"]
                .as_str()
                .unwrap()
                .contains("AUD_USD")
        );
    }

    /// Just after the start the demo's history is being taken in: nothing is held yet, or part
    /// of it. The examples are placed on the days it will hold (30 days to today), not on what is
    /// in so far or as written, and say that a run waits until it ends (QV, 12-28).
    #[test]
    fn the_currency_examples_are_placed_on_the_history_that_is_coming() {
        let today = qrp_data::Date::parse("2026-12-28").unwrap();
        let written = qql_examples(Some("fx_trial"));
        let first = |examples: &Value| examples["examples"][0].clone();
        let mut partial = pairs_held(&[("USD_JPY", "2026-11-28", "2026-12-10")]);
        partial["pairs"][0]["taking_in"] = json!(true);
        for pairs in [json!({"pairs": []}), partial] {
            let mut placed = written.clone();
            place_fx_examples(&mut placed, &pairs, today);
            let example = first(&placed);
            assert_eq!(
                (&example["query"]["from"], &example["query"]["to"]),
                (&json!("2026-11-28"), &json!("2026-12-29")),
                "{pairs}"
            );
            let note = example["placed"].as_str().unwrap();
            assert!(note.contains("FX_HISTORY_STARTING"), "{note}");
            // What to do is in the words (no HTTP header reaches an AI over stdio): not an
            // empty result nor a success; again in 2 seconds, a few times; then tell the person.
            assert!(
                note.contains("neither an empty result nor a success")
                    && note.contains("about 2 seconds")
                    && note.contains("準備中です")
                    && note.contains("2秒ほどあけて"),
                "{note}"
            );
        }
        // Held and not taking in: what it holds.
        let held = pairs_held(&[("USD_JPY", "2026-12-01", "2026-12-20")]);
        let mut placed = written.clone();
        place_fx_examples(&mut placed, &held, today);
        let example = first(&placed);
        assert_eq!(
            (&example["query"]["from"], &example["query"]["to"]),
            (&json!("2026-12-01"), &json!("2026-12-21"))
        );
        assert!(
            !example["placed"]
                .as_str()
                .unwrap()
                .contains("FX_HISTORY_STARTING")
        );
    }

    /// What an example says of its windows follows what was placed: on short data the
    /// window is shorter and the words say so; where 245 sessions fit, the words are the
    /// written ones (dot's reading of 12-27: "1-year windows" over 183 sessions).
    #[test]
    fn the_words_of_an_example_follow_its_placed_windows() {
        let written = qql_examples(None);
        let find = |value: &Value, name: &str| {
            value["examples"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == name)
                .unwrap()
                .clone()
        };
        let place = |first: &str, last: &str| {
            let mut placed = written.clone();
            place_examples(&mut placed, &json!({"first": first, "last": last}));
            placed
        };
        // Data that holds the window: nothing is said differently.
        let long = place("2021-11-01", "2026-10-30");
        for example in long["examples"].as_array().unwrap() {
            let before = find(&written, example["name"].as_str().unwrap());
            assert_eq!(example["purpose"], before["purpose"], "{}", example["name"]);
            assert_eq!(example["read"], before["read"], "{}", example["name"]);
        }
        assert_eq!(
            find(&long, "portfolio_windows")["query"]["windows"]["sessions"],
            245
        );
        // Short data: the window is shortened and no example still calls it a year.
        let short = place("2024-12-02", "2026-10-30");
        for example in short["examples"].as_array().unwrap() {
            let sessions = example["query"]["windows"]["sessions"].as_u64();
            let words = format!("{} {}", example["purpose"], example["read"]);
            if sessions.is_some_and(|n| n != 245) {
                assert!(!words.contains("1-year windows"), "{}", example["name"]);
                assert!(
                    !words.contains("245 is about one year"),
                    "{}",
                    example["name"]
                );
                assert!(
                    example["placed"]
                        .as_str()
                        .unwrap()
                        .contains("windows.sessions shortened"),
                    "{}",
                    example["name"]
                );
            }
        }
        let windows = find(&short, "portfolio_windows");
        let now = windows["query"]["windows"]["sessions"].as_u64().unwrap();
        assert!(now < 245);
        assert!(
            windows["purpose"]
                .as_str()
                .unwrap()
                .contains(&format!("windows of {now} sessions")),
            "{}",
            windows["purpose"]
        );
        assert!(
            windows["read"]
                .as_str()
                .unwrap()
                .contains(&format!("here {now} is about")),
            "{}",
            windows["read"]
        );
        // The example whose `read` counts windows says its counts are of the period as written.
        let seeds = find(&short, "portfolio_random_entry_seeds");
        assert!(
            seeds["placed"]
                .as_str()
                .unwrap()
                .contains("of the period as written")
        );
    }

    /// One mistake two roles read is told once, with the other role named; mistakes at
    /// different places stay apart.
    #[test]
    fn a_diagnostic_two_roles_share_is_told_once() {
        let d = |role: &str, start: u64| json!({"code": "DSL_UNKNOWN_FUNCTION", "message": "m", "role": role, "span": {"start": start, "end": start + 3}});
        let told = once(&[d("filter", 4), d("exit", 4), d("exit", 40), d("exit", 4)]);
        assert_eq!(told.len(), 2);
        assert_eq!(told[0]["role"], "filter");
        assert_eq!(told[0]["also_in"], json!(["exit"]));
        assert!(told[1].get("also_in").is_none());
    }

    /// The lines two scripts differ by, with the lines around them and where each run starts.
    #[test]
    fn a_diff_gives_the_changed_lines_with_two_lines_around() {
        let a: Vec<&str> = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight"
            .lines()
            .collect();
        let b: Vec<&str> = "one\ntwo\nthree\nfour\nFIVE\nsix\nseven\neight\nnine"
            .lines()
            .collect();
        let steps = line_steps(&a, &b);
        assert_eq!(steps.iter().filter(|(sign, _)| *sign == '-').count(), 1);
        assert_eq!(steps.iter().filter(|(sign, _)| *sign == '+').count(), 2);
        assert_eq!(
            unified(&steps),
            "@@ -3 +3 @@\n three\n four\n-five\n+FIVE\n six\n seven\n eight\n+nine\n"
        );
        assert_eq!(unified(&line_steps(&a, &a)), "");
        assert_eq!(unified(&line_steps(&[], &["x"])), "@@ -1 +1 @@\n+x\n");
        assert_eq!(unified(&line_steps(&["x"], &[])), "@@ -1 +1 @@\n-x\n");
    }

    /// A diagnostic says its line and column (from 1, in characters) and gives that line.
    #[test]
    fn a_diagnostic_is_placed_by_line_and_column() {
        let script = "import a\n買い = s.close > 終値x\nexit: 1";
        let at = script.chars().position(|c| c == '終').unwrap();
        let placed = placed(
            json!({"code": "X", "span": {"start": at, "end": at + 3}}),
            script,
        );
        assert_eq!(
            (&placed["line"], &placed["column"]),
            (&json!(2), &json!(16))
        );
        assert_eq!(placed["line_text"], "買い = s.close > 終値x");
        let first = super::placed(json!({"span": {"start": 0, "end": 1}}), script);
        assert_eq!((&first["line"], &first["column"]), (&json!(1), &json!(1)));
        // One without a span is left as it is.
        assert_eq!(
            super::placed(json!({"code": "Y"}), script),
            json!({"code": "Y"})
        );
    }

    /// Every example compiles as qql_run would take it: a search or template with its DigScript
    /// expressions, and a portfolio with its definition, parameters and axes.
    #[test]
    fn every_qql_example_compiles() {
        let all = qql_examples(None);
        let examples = all["examples"].as_array().unwrap();
        for kind in EXAMPLE_KINDS {
            let some = qql_examples(Some(kind))["examples"]
                .as_array()
                .unwrap()
                .len();
            assert!(some > 0, "{kind}");
            assert_eq!(
                some,
                examples.iter().filter(|e| e["kind"] == kind).count(),
                "{kind}"
            );
        }
        for example in examples {
            let name = example["name"].as_str().unwrap();
            let query = &example["query"];
            assert_eq!(query["kind"], example["kind"], "{name}");
            for key in ["purpose", "read"] {
                assert!(example[key].is_string(), "{name}: {key}");
            }
            if let Some(fx) = query["kind"]
                .as_str()
                .filter(|kind| kind.starts_with("fx_"))
            {
                // An FX example writes its rules in the query, or a script that is not saved
                // (no saved Strategy), so it compiles with no Service.
                assert!(
                    query["strategy"].is_null()
                        || (fx == "fx_trial"
                            && query["strategy"]["definition"]["script"].is_string()),
                    "{name}: the rules are in the example"
                );
                let compiled = match fx {
                    "fx_search" => qrp_qql::fx_search::compile(query).map(|_| ()),
                    "fx_trial" => {
                        crate::qql::fx_trial_query(std::path::Path::new("."), query).map(|_| ())
                    }
                    "fx_trial_pairs" => {
                        qrp_qql::fx_trial_pairs::compile(query, &qrp_qql::fx_trial::compile)
                            .map(|_| ())
                    }
                    _ => qrp_qql::fx_trial_vary::compile(query).map(|_| ()),
                };
                compiled.unwrap_or_else(|e| panic!("{name}: {} {}", e.code, e.message));
            } else if query["kind"] == "portfolio" || query["kind"] == "instruments" {
                // Self-contained: a copied example must not lean on a saved version (its id
                // and parameters change), so the Strategy is written in the query.
                assert!(
                    query["strategy"]["definition"].is_object(),
                    "{name}: the Strategy is defined in the example"
                );
                let resolve = |strategy: &Value| {
                    let lowered = crate::strategies::lowered(&strategy["definition"])
                        .unwrap_or_else(|e| {
                            panic!("{name}: definition {}", String::from_utf8_lossy(&e.body))
                        });
                    let definition = lowered.definition();
                    if let Err(diagnostics) = qrp_strategy::Strategy::compile(&definition, &[]) {
                        panic!("{name}: {diagnostics:?}");
                    }
                    Ok(qrp_qql::portfolio::Resolved {
                        source: strategy["definition"].clone(),
                        definition,
                    })
                };
                if query["kind"] == "instruments" {
                    qrp_qql::instruments::compile(query, &resolve)
                        .unwrap_or_else(|e| panic!("{name}: {} {}", e.code, e.message));
                } else {
                    let portfolio = qrp_qql::portfolio::compile(query, &resolve)
                        .unwrap_or_else(|e| panic!("{name}: {} {}", e.code, e.message));
                    // A copied example must run as it is: every run names its Settings.
                    assert!(
                        portfolio.runs_without_settings().is_empty(),
                        "{name}: a portfolio example names its Settings"
                    );
                    // One changed run is a `vary` of one axis with one patch (qql_run says so).
                    if name == "portfolio_windows" {
                        let mut one = query.clone();
                        one["vary"] =
                            json!([{"name": "change", "patches": {"fewer": {"max_positions": 3}}}]);
                        qrp_qql::portfolio::compile(&one, &resolve)
                            .unwrap_or_else(|e| panic!("one patch: {} {}", e.code, e.message));
                    }
                }
            } else {
                // A search's `entries` name their Strategies as the other kinds do, written in
                // the query.
                let resolve = |strategy: &Value| {
                    let lowered =
                        crate::strategies::lowered(&strategy["definition"]).map_err(|_| {
                            qrp_qql::QqlError::new(
                                "INVALID_DEFINITION",
                                format!("{name}: definition"),
                            )
                        })?;
                    Ok(qrp_qql::portfolio::Resolved {
                        source: strategy["definition"].clone(),
                        definition: lowered.definition(),
                    })
                };
                qrp_qql::compile_with(query, &qrp_dsl::expand::NoFeatures, &resolve)
                    .unwrap_or_else(|e| panic!("{name}: {} {}", e.code, e.message));
            }
        }
    }
}
