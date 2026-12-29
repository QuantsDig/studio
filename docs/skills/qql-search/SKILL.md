---
name: qql-search
description: Write a QuantsDig QQL search with qql_run, a table of decision day × instrument with let columns, a where filter, forward measures and grouped aggregations (IC, quintiles, by year or regime). Use when examining an indicator or a condition on Japanese equities.
---

# QQL search

A search is a table of decision day × instrument over `period`. Run it with `qql_run`. Start from a worked query of `qql_examples` (kind `search`, `feature` or `condition`) and change it.

## The parts of a query

- `inputs`: the aliases the expressions read. The default is `input primary s: equity_bar`. Restrict the universe to market divisions with `input primary s: equity_bar markets 111,112` (111 Prime, 112 Standard, 113 Growth). Cross-sectional functions such as `rank` then count only those markets.
- `let`: names DigScript expressions as columns. A let may use earlier let names. A saved 分析指標 can be called by name: `rsi(s, Period=14)`, or `rsi@2(s, Period=14)` for a version.
- `where`: keeps the rows where a DigScript condition is true.
- `measure`: values after the decision day.
- `agg` with `group_by`: groups the rows and aggregates. Without `agg` the result is the detail rows (date, code, the let columns).
- `having`: a condition over the agg columns, for example `n >= 30 & r > 0`. It keeps only the groups where it is true.
- `order_by`, `limit` (default 200, at most 10000), `offset`.

`strategy_check` with `help: true` returns the DigScript reference (fields with units, operators, each function with an example).

## Measures

- `fwd_return(h)`: the adjusted close h sessions later over the adjusted open of the next session, minus 1.
- `fwd_excess(h)`: `fwd_return` minus its equal-weight mean over the day's universe.
- `fwd_max_return(h)`, `fwd_min_return(h)`: the highest high / lowest low of the next h sessions over the next session's adjusted open, minus 1.
- `fwd_days_to_max(h)`, `fwd_min_vs_close(h)`, `open_gap()`.

Measure names and measure functions may appear only in `agg`. A let, a where or a group_by that reads them is refused with `QQL_LOOKAHEAD`, and so is a detail query with a measure.

## Grouping keys

`year(date)`, `month(date)`, `weekday(date)`, `segment(n)`, `date`, `code`, `regime(condition)`, `bucket(value, k)` (1..k by the day's rank), `key(x)`, `sector(g)` with an `input g: sector33`, and `part(YYYY-MM-DD)`.

`part(date)` gives "learn" before the date and "test" from it on. Put it with other keys: the table then also returns `tried` (the combinations of the other keys) and `split` (the Spearman of the first aggregation between the two parts, and the test place of the best of the learning part). Select on learn, confirm on test, and count `tried` when you report the best.

## Aggregations

`count()`, `days()`, `mean(x)`, `median(x)`, `quantile(x, p)`, `std(x)`, `min(x)`, `max(x)`, `daily_mean(x)`, `sum(x)`, `sumsq(x)`, `rank_corr(x, y)` and `t_nonoverlap(daily_mean(x) | rank_corr(x, y), h)`.

- `rank_corr(x, y)` is the mean over days of the day's Spearman correlation: the IC.
- `daily_mean(x)` weighs by day. `mean(x)` weighs by row. Read `t_nonoverlap` beside `daily_mean(x)`.
- In `t_nonoverlap(…, h)`, h must be at least the horizon of the measure x reads. Closer days share their holding.
- x is a row expression over the let and measure columns. `mean(a > 1 & b < 0)` is the share of rows where both hold. `mean(if(c, x))` is the mean of x where c is true.

## A saved Strategy's Entry as a condition

Give `entries` (`{name: {strategy: {id, version}}}`) and write `entry_lit(name)` in `where` or a `let`, joined with `!`, `&`, `|` and parentheses. It cannot stand inside a function call or a comparison. The answer's `entry_counts` gives each Entry's lit / not_lit / unknown rows.

## Before a large query

Pass `explain: true` to get its size (decision days, universe rows, groups, values against the limit) without running it.

`codes` and `dates` keep only those rows, like `where`. The expressions still see every instrument and day, so they cost as much.

## Reading the result

- `total_rows` and `total_groups` always come back, with `truncated`. Page a long result with `offset`, and give `order_by` so that the pages do not move.
- A failure carries the code of the first problem. `DSL_INSUFFICIENT_HISTORY` also carries `earliest_from`: the first day a period can start on.
- Hand the user `page_url`.
