---
name: qql-strategy-testing
description: Test a QuantsDig Strategy with qql_run. Choose between kind instruments (judge an Entry or an Exit on each instrument alone) and kind portfolio (run it as an account over windows), compare variants in one query, and count the tries. Use when tuning or checking a trading Strategy on Japanese equities.
---

# Testing a Strategy

Check a definition with `strategy_check` first: an empty diagnostics list means it can run. `qql_examples` has worked queries of kind `instruments` and `portfolio`, and `which_query` on choosing between them.

## Which query for which question

- Tuning an Entry or an Exit (conditions, thresholds, stop widths, hold limits): `kind: "instruments"`.
- Checking a Strategy already decided, and questions of slots, cash and start date: `kind: "portfolio"`.

Never decide an Entry or an Exit by a portfolio run. Its result flips with the cash and the slots: which instruments the cash happened to afford.

## instruments: each instrument alone

Every instrument is traded independently with cash that does not run out, one position at a time, at the next open. The ranking, `max_positions` and the budget are ignored. The Entry's threshold, the Filter and the population rules still apply.

Required: `strategy` (`{id, version}` or `{definition}`: an unsaved definition needs no save), `parameters`, `period`, `commission_rate`, `slippage_bps`.

The result:

- `e`: the distribution over the traded instruments of the end value as a multiple of the first entry. `above_1` is the share above 1. `gains` / `losses`, `net`, `gain_to_loss` and `tails` show which side weighs more. They carry no label.
- `d`: whether the instrument was held at the close of the day of its highest high of the period.
- `worst` / `best`: the `top` traded instruments by e.

To compare changes on the same Entry, give `variants` (`{name: patch}`, 1-16, `{}` changes nothing) with a `baseline`. A patch edits the script (`set`, `entry_add`, `entry_drop`, `exit_add`, `exit_drop`, `exit_held_add`, `exit_held_drop`, `select_add`) or sets `parameters`. Read `paired`: the difference of the first trades' returns per instrument, only where both began with the same buy.

`ablate: "entry" | "exit"` makes the variants for you: `base` plus one variant per condition with it removed.

More, each on request:

- `grade: true`: the Entry and the Exit graded apart. It costs the run about 60% again.
- `trade_list`: one row per trade. `trade_stats`: the same trades grouped, without pulling the rows.
- `top_k`: only the k best Entry scores of each decision day.

## portfolio: the Strategy as an account

`strategy`, `parameters`, `period`, `windows`, `initial_cash`, `settings` (required), `commission_rate` or `provider`, `slippage_bps`, `withholding_tax`.

- `windows: {sessions: n, step_sessions?: s}`: one window of n sessions from each month's first session, or every s sessions. Sessions are trading sessions: 245 is about one year.
- `settings`: `{target_gross_budget_jpy, minimum_purchasable_lots}`, or `{budget_follows_cash: true, minimum_purchasable_lots}`. Left out, the query is refused with `QQL_SETTINGS_REQUIRED`, which says the values to copy.

A single run depends a lot on luck (the start date, which instruments cash and slots fitted). Vary the parameters and the start dates, and read the distribution.

## Variants in ONE query

Write the variants in one query with `vary`, not one call each. It costs far less: the expressions of all runs are evaluated together.

- `vary` is an array of axes. Every combination of their options is a run.
- `{name, parameter, values: [...]}` sets a declared parameter.
- `{name, patches: {label: patch}}` changes fields.
- `average` (axes such as a seed) groups the runs differing only there.
- `baseline` (`{axis: label}`) adds `diff` to each group.
- `by` (part, start_year) divides the windows in each group.
- `split: {at: date}`: windows ending before it learn, windows starting on or after it evaluate.

Limits: up to 64 different definitions-with-parameters and 4000 windows × runs. Two runs that come to one computation are refused (`QQL_DUPLICATE_RUN`).

`explain: true` shows the plan (runs, windows, the runs the data would refuse) without running or recording anything.

## Counting the tries

After picking the best of many `vary` runs, add `deflate: true` and select `deflated`. It gives the Deflated Sharpe Ratio: the chance that the best run is better than luck given how many were tried. The count of tries is QuantsDig's (this query's runs plus the different runs of the same saved Strategy in the history). It is not yours to state.

## Reading and saving

- `select` narrows or widens what comes back: metric paths, the sections `runs`, `rows`, `split`, `deflated`, or `*`.
- A run the data refuses has `refused` with the reason, and the others go on.
- Hand the user `page_url`.
- `strategy_save` keeps a conclusion as a new version. Parameter values are not saved: give the chosen values as the defaults in the script. Have the user approve the save.
