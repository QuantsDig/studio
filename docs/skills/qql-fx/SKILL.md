---
name: qql-fx
description: Write QuantsDig FX queries for qql_run (fx_search, fx_trial, fx_trial_pairs and fx_trial_vary) on the BID/ASK bars of currency pairs. Covers when a rule judges and fills, limit entries, reading higher frames and other pairs, trading hours, varying values by grid or sample with effects and narrow, several pairs at once, and costs. Use for any question about currency pairs.
---

# FX queries

The four FX kinds of `qql_run` read the 1-minute BID/ASK bars of a pair (`asset`, for example `gmo.fx.usdjpy.m1`) on the bars of `frame` (`m1`, `m5`, `h1`, `h4`, ...). `qql_examples` has one worked query of each kind to copy: pass `kind`.

- `fx_search`: the forward move of the bars a condition holds on.
- `fx_trial`: one rule on one pair, with costs.
- `fx_trial_pairs`: the same rule over several pairs.
- `fx_trial_vary`: many values of a rule's names in one query.

## When a rule judges and fills

A trial judges on a bar's close and fills at the next bar's open. An expression that reads a later bar is refused.

With a side's `entry_limit` (`{from?: bid|ask|mid, offset?, bars?, beyond?}`) the entry is a limit order instead: it is put `offset` away from that quote's close, waits `bars` bars, and fills at the order's price in the bar whose ASK (for a buy) or BID (for a sell) came to it. Orders that did not fill are counted in `limit_unfilled`. This is for trials only, not for the calls of a bound Strategy.
With a side's `entry_stop` (`{level, bars?}`; `level` is a price or a number expression read at the decided bar's close, e.g. a confirmed swing's price) the entry is a stop order: it waits `bars` bars and fills when the ASK (buy) or BID (sell) reaches the level, at the level, or at the open of a bar that opens beyond it, with `slippage_bps` like a market order. Not together with `entry_limit`; counted in `stop_orders` / `stop_unfilled`; trials only.

With top-level `"intrabar": true` (trials only) a longer frame's rules are judged at every minute with the bar being made (its minutes so far) as the last bar, not once at the bar's close: an entry is decided at most once per bar per side and fills at the next minute's open; `max_bars` etc. stay in the frame's bars (counted as minutes inside). Refused with other frames/pairs read in the expressions, `horizons`, `expected`, `until`, and in calls. Read a still-forming upper frame with a minute primary instead (`max_since(lag(h1.is_new, 1), m.high, start=first)`).

## Writing the rule

- In a saved Strategy's script `entry(a, b)` is a AND b, and `exit(a, b)` is a OR b. Write `exit(a & b)` to leave only when both hold.
- The ways out a script can write, each once a side (`side = short` for the short side): `exit(cond)`, `stop_loss(ratio)`, `take_profit(ratio)`, `max_bars(n)`. A ratio is a share of the entry price (0.002 is 0.2%) or an expression, read at the bar the entry is decided on (`stop_loss(2 * atr / m.close)` keeps the ATR of the entry).
- Several lots (since 2026-12-20; trials and the watching of signals, not yet the orders sent for a mark): `add(cond, qty = 1, max_lots = 4)` adds a lot of `qty` times the first entry at the next open while held (up to `max_lots` held), `scale_out(cond, qty = 0.5)` closes `qty` times the **first entry** (not a share of what is left) from the oldest lot, once per trade for each of up to four statements, `stop_loss` / `take_profit` / `stop_trail` / `max_bars` act on each lot alone, `stop_loss_all(ratio)` / `take_profit_all(ratio)` / `max_bars_all(n)` on the whole position (from the quantity-weighted average entry). A trade is everything until nothing is held, so win rates do not change with the number of partial closes; its return is the money its fills won over what they put in (quantity × entry price), and the trades carry `legs`, `lots`, `max_qty`; the result's `legs` table has one row per fill. A bar that closes anything does not add. The calls carry `qty` for a lot added and a part closed (not for the first entry or the close that ends the trade). In a query the same are the `add`, `scale_out`, `stop_loss_all`, `take_profit_all`, `max_bars_all` keys of a side.
- A stop moved while the position is held (since 2026-12-19): `stop_trail(ratio)` moves the stop after each close to that distance from the close, `stop_breakeven(ratio)` moves it to the entry price once the close is that far in profit, `stop_step(number)` is the smallest move. Both go beside a `stop_loss` and only move towards the price. `stop_loss_close(ratio)` and `take_profit_close(ratio)` look at the close of a bar instead of a touch inside it. A script that writes any of these five can be tried, varied and saved, but not bound to live signals yet (the binding answers `STRATEGY_TRIAL_ONLY`): tell the user before saving one they mean to trade.
- `rolling_std(x, n)` divides by n − 1; `rolling_std(x, n, ddof=0)` by n, as most charting tools' Bollinger bands do.
- A value carried from bar to bar (since 2026-12-19): in a script, `carry n = if(m.close > m.open, prev.n + 1, 0) from 0`; in a query's `let`, `"n": "carry if(m.close > m.open, prev.n + 1, 0) from 0"`. `prev.n` is the value a bar before, `prev(n, 2)` two bars before (up to 8), `from` what `prev` reads on the first bars. Inside the line, what depends on `prev` takes only same-bar operations (arithmetic, comparisons, `if`, `max`, `min`, `abs`, `clip`); outside it the name is an ordinary series (`rolling_max(n, 5)`). An unknown bar is carried as unknown, so read the last close as `carry last = m.close from m.close` and `prev.last`, not `lag(m.close, 1)`. A script that writes `carry` can be tried, varied and searched but not bound to live signals yet.
- The end of the least-squares line over the last n bars (a regression value, as a squeeze momentum line uses) is `3 * wma(x, n) - 2 * rolling_mean(x, n)`; its slope a bar is `6 * (wma(x, n) - rolling_mean(x, n)) / (n - 1)`.
- A supertrend: `supertrend_side(upper, lower, m.close)` is 1 while the close is above the line that follows the two bands and -1 below it, `supertrend_line(...)` the line. Write the bands yourself, for example `mid + 3 * atr` and `mid - 3 * atr` with `mid = (m.high + m.low) / 2` and `atr = wilder_mean(tr, 10, start=first)`.
- Higher frames are read by name: `h1.close`, `h4.high`, `d1.close`.
- Another pair is read as `eurjpy.close`. A pair by its currencies' roles is `rate(base, jpy)`.
- There is no `floor`. `max` and `min` take two values.
- A Strategy that names no pair is written `market(fx, frame = h4)` without an asset. The trial, and the binding of its signals, name the pair.
- The hours to trade can be given from outside the rule with `hours` (`entry_jst`, `flat_jst`).
- A trial reads a Strategy's script instead of `frame`, `let`, `long` and `short`: `"strategy": {"id": "s12", "version": 3}` for a saved one (the latest when `version` is left out), `"strategy": {"definition": {"script": "..."}}` for one that is not saved, such as an edited script before saving. Run the saved version and the changed script with the same `from`, `to` and `slippage_bps` to compare them.

## Varying values: fx_trial_vary

Up to 6 names are varied, up to 10,000 runs. A name written alone in `stop_loss`, `take_profit`, `max_bars` (whole numbers) or a time of `hours` is varied too. A time's value is minutes since 00:00 JST: 570 is 09:30.

When the product of the values is too many runs, do not thin the grid by hand. Give `sample` (`{runs: 500}`) with a range for each name of `vary` (`from`, `to`, `whole: true` for whole numbers, `scale: log` for lengths): the runs are points spread evenly over all the ranges at once.

With a sample:

- `effects: {}` adds what each name does: the runs cut by the name's value, the spread of the parts' medians (`width`), in how many random parts of the runs the best part beat the worst (`agree`), and for each two names what they do together beyond each alone (`pairs.beyond_each`). `effects.all` is the share of runs above 0 and the median over the ranges.
- `narrow: {}` then adds stages of points around the places that did best: level ground before a lone peak, several places at once, each stage in a box half as wide. `narrow.places` are the places now. `narrow.edges` are the names whose range ended inside a place's box: widen that range and run again.

- A saved Strategy is varied with its `strategy` and `"auto": {}`: its `$name` values are the ones varied, each over its `@range` when the script gives one.

## Several pairs at once

An `fx_trial_vary` takes `assets` (a list) instead of `asset` to try every run on several pairs. A row is the pairs together, in returns only (no pips), with `positive_pairs` and `pairs_traded`. One unit a pair is summed, so a pair that moves more weighs more.

## Costs

- The spread comes from the bars.
- `slippage_bps` is yours to give.
- The broker's commission of a fill is taken only when `commission_rate` is given (a share of the fill's amount; GMO Coin's API orders: 0.00002), at the entry and at the exit.

## Handing over

Say how many runs were tried, not only the best one. Give the user the result's `page_url`. The bars are the user's own licensed data: do not paste rows of prices, publish them or pass them to other services.

In a saved FX script (`entry_limit`/`entry_stop` are trials only; the watching and the orders refuse them with `STRATEGY_TRIAL_ONLY`): `entry_limit(offset, from = mid, bars = 2, beyond = 0.00001, side = short)`, `entry_stop(level, bars = 3)` are the query's keys of the same names, and `intrabar()` (one, no arguments) is `"intrabar": true`. `intrabar` runs in a single `fx_trial` and in the watching of signals (a decision each minute; not with `ema`/`wilder_mean`/`swing_*`/`max_since` or lots there), not in vary/pairs/search, and a mark for orders is refused for it yet.
