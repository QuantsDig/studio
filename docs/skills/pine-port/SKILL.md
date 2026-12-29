---
name: pine-port
description: Move a TradingView Pine Script strategy the user pastes into a QuantsDig Strategy (DigScript) for currency pairs. Sort every Pine call into moves as it is, moves with a different value, or does not move. Write the script, check it, run an FX trial and list every difference for the user. Use when the user pastes Pine Script or asks to port, convert or rewrite a TradingView strategy or indicator.
---

# Moving a Pine Script strategy to DigScript

The result is a Strategy script for currency pairs (`market(fx, …)`): one position per side, entries at the next bar's open, sizes set where the Strategy is bound to a pair. It will not reproduce TradingView's numbers. What can be shown is that the script passes the check and that its trades fall on about the same bars. Say so before starting.

The Pine side of the table is written from general knowledge of Pine v5. When the pasted script behaves differently from what the table says, believe the script and tell the user.

## 1. Read the Pine and sort it

List every `ta.*`, `request.*`, `input.*`, `strategy.*` call and every `var` / `:=`. Put each into one of the three groups below. Tell the user the second and third groups before writing anything: they decide whether a port without those parts is worth having.

## 2. Moves as it is

```digscript
market(fx, frame = h1)

$n: 14
src = m.close

sma = rolling_mean(src, $n)
ema_ = ema(src, $n, start=first)
rma = wilder_mean(src, $n, start=first)
wma_ = wma(src, $n)
linreg = 3 * wma(src, $n) - 2 * rolling_mean(src, $n)
linreg_slope = 6 * (wma(src, $n) - rolling_mean(src, $n)) / ($n - 1)
highest = rolling_max(m.high, $n)
middle = rolling_median(src, $n)
alma_ = alma(src, $n, 0.85, 6)
lowest = rolling_min(m.low, $n)
back = lag(src, 3)
change = difference(src, 1)
roc = pct_change(src, $n) * 100
cross_over = sma > ema_ & lag(sma, 1) <= lag(ema_, 1)
cross_under = sma < ema_ & lag(sma, 1) >= lag(ema_, 1)
up = wilder_mean(max(difference(src, 1), 0), $n, start=first)
down = wilder_mean(max(0 - difference(src, 1), 0), $n, start=first)
rsi = 100 * up / (up + down)
tr = max(m.high - m.low, max(abs(m.high - lag(m.close, 1)), abs(m.low - lag(m.close, 1))))
atr = wilder_mean(tr, $n, start=first)
macd = ema(src, 12, start=first) - ema(src, 26, start=first)
signal = ema(macd, 9, start=first)
stoch_k = 100 * (m.close - lowest) / (highest - lowest)
tp = (m.high + m.low + m.close) / 3
cci = (tp - rolling_mean(tp, $n)) / (0.015 * rolling_mean_abs_dev(tp, $n))
dev = rolling_std(src, $n, ddof=0)
bb_upper = sma + 2 * dev
since = bars_since(cross_over, start=first)
total = cumulative_sum(change, start=first)
corr = rolling_corr(src, m.high, $n)
upper_frame = d1.close
other_pair = eurusd.close

entry(cross_over & rsi < 70 & m.hour >= 9 & m.weekday != 5)
exit(cross_under)
stop_loss(0.004)
take_profit(0.008)
max_bars(48)
```

Line by line: `ta.sma`, `ta.ema`, `ta.rma`, `ta.wma`, `ta.linreg(x, n, 0)` (the end of the least-squares line over the last n bars is exactly `3 * wma - 2 * sma`; with an offset k subtract `k * linreg_slope`), `ta.highest`, `ta.lowest`, `ta.alma` (write Pine's defaults 0.85 and 6 out; `floor=true` has no counterpart: say so), `ta.median` (the middle of the last n values; the mean of the two middle ones for an even n. Pine's own value for an even n was not checked: say so if the port uses one), `x[3]`, `ta.change`, `ta.roc`, `ta.crossover`, `ta.crossunder`, `ta.rsi` (three lines), `ta.tr(true)`, `ta.atr`, the MACD line and its signal, `ta.stoch`, `hlc3`, `ta.cci`, `ta.stdev` and the width of `ta.bb` (Pine divides by n: write `ddof=0`; without it `rolling_std` divides by n − 1), `ta.barssince`, `ta.cum`, `ta.correlation`, `request.security` of the same symbol on a higher timeframe (frames m5, m15, h1, h4, d1: only bars that have closed are read), `request.security` of another currency pair (same frame).

- `input.int` / `input.float` become parameter lines (`$n: 14`), with a comment line above and a range line when the Pine input has `minval` / `maxval`. The reference of the check tool shows both attributes.
- Hours are Japan time: `m.hour`, `m.weekday` (1 Monday to 7 Sunday), and London's and New York's own clocks as fields of `m`. A session filter is better written as the `hours(entry = 09:00-15:00, flat = 05:30)` statement.
- `strategy.entry` long with a condition is `entry(cond)`; short is `entry(cond, side = short)`. `strategy.close` is `exit(cond)`. `strategy.exit` with a stop and a limit is `stop_loss(ratio)` and `take_profit(ratio)`, each a ratio of the entry price (0.004 is 0.4%). Statements for the short side carry `side = short`.
- A Pine `strategy.entry` the other way while a position is held reverses it (closes and enters at the same bar). A trial does this when the whole position is closed at a bar's close (`exit`, `max_bars`, `stop_loss_close`, `take_profit_close`) and the entry of the other side is true at that bar: both fill at the next open (a close inside the bar by a stop or a take-profit does not reverse). The same side's entry is not taken again.
- Ichimoku lines are written with `rolling_max`, `rolling_min` and `lag`.
- `request.security` of a longer frame: a rule reads the last bar of the longer frame (`h1.close`, `d1.close`) that has ended by the end of its own bar, never a bar in the making. Pine's `close[1]` with `lookahead_on` is the longer frame's bar before the one the chart bar is in, on every chart bar of it, so it differs from `h1.close` on the last chart bar of each longer bar (there the longer bar has just ended); write it as `if(h1.is_new, lag(h1.close, 1), h1.close)`. A `security` without `[1]` and without `lookahead_on` shows the bar in the making (it repaints), which has no counterpart: say so and port the confirmed form.
- A longer frame's bar still in the making (Pine's repainting `security`, `high` of the hour so far): use a finer primary (`m1`) and read it from its start: `max_since(lag(h1.is_new, 1), m.high, start=first)` / `min_since(lag(h1.is_new, 1), m.low, start=first)`. At each primary bar it is what the bar in the making has been up to there (no later bar is read); it is evaluated on the one-minute grid in trials and in live (known-limits R60).

## 3. Moves with a different value (tell the user each one used)

- `ta.stdev(x, n, false)` (the unbiased one) is `rolling_std(x, n)`; the default one is in the table above.
- `ta.valuewhen(cond, x, k)`: `value_when(cond, x, start=first, nth = k + 1)` (Pine counts from 0, here from 1, up to 8).
- `ta.pivothigh` / `ta.pivotlow`: only with the same bars left and right, as the valley and peak expressions of the reference.
- `x[n]` of a value that is unknown on some bar after a known one (a `&`, `|` or `if` whose branches have different warm-ups, such as `rsi > 50 | close > ta.highest(high, 20)`): `lag(x, n)` skips the unknown bars and counts the known ones, Pine's `x[n]` counts every bar. The first few bars of `lag` then differ from Pine (after the warm-up they are the same). Say so when the entry could fire in those bars. To count every bar as Pine does, write the value as a `carry` line and read `prev.name` (it counts an unknown bar as a bar).
- Stops in ticks or prices: turn into a ratio of the entry price, and say the ratio depends on the pair's price level.
- A higher timeframe read with lookahead on, or reading the bar still forming: here only closed bars are read. The ported result looks worse because the look into the future is gone. Say this plainly.
- A trailing stop (`strategy.exit` with `trail_points` / `trail_offset`, or a stop line the script ratchets by hand): `stop_trail(ratio)` beside `stop_loss(ratio)`. It moves once a bar, after the close, to that distance from the close, and only towards the price; Pine trails inside the bar from the highest price. `stop_breakeven(ratio)` moves the stop to the entry price once the close is that far in profit. A script that writes them can be tried but not bound to live signals yet: say so.
- `ta.supertrend(factor, n)` and the hand-made versions of it (two lines `up` and `dn` that ratchet with `:=`, and a `trend` that flips): `supertrend_side(upper, lower, m.close)` and `supertrend_line(...)`, with the two bands written out (example below). The side is 1 while the close is above the line and -1 below: the opposite sign of Pine's `direction`. The rule is `ta.supertrend`'s. A hand-made script that flips against the band of the bar before can turn one bar apart; one that takes the ATR as a plain mean (`ta.sma(ta.tr, n)`) writes `rolling_mean(tr, n)` for it.

```digscript
market(fx, frame = h1)

tr = max(m.high - m.low, max(abs(m.high - lag(m.close, 1)), abs(m.low - lag(m.close, 1))))
atr = wilder_mean(tr, 10, start=first)
mid = (m.high + m.low) / 2
side = supertrend_side(mid + 3 * atr, mid - 3 * atr, m.close)

entry(side == 1 & lag(side, 1) == -1)
exit(side == -1)
stop_loss(0.01)
```

- Fills and costs: both fill at the next bar's open, but here the spread comes from the bar's own BID and ASK, and `m.close` is the mid price. Commission and slippage settings of the Pine are not carried.

### A carried variable said another way

A `var` that is assigned with `:=` does not move as written, but four common shapes are a function here. Each is a condition of the bars, not of the position. Show the user the rephrasing, and say that before the first event the value is unknown (Pine starts from its initial value).

| The Pine shape (in words) | Here |
|---|---|
| A counter that adds 1 while a condition holds and goes back to 0 when it does not | `bars_since(!cond, start=first)` |
| A value stored on the bar a condition is true and kept until the next one | `value_when(cond, x, start=first)` |
| The highest (lowest) value since the bar a condition was true, updated every bar | `max_since(cond, x, start=first)` (`min_since`) |
| A switch turned on by one condition and off by another | `bars_since(on, start=first) < bars_since(off, start=first)` |

```digscript
market(fx, frame = h1)

fast = rolling_mean(m.close, 10)
slow = rolling_mean(m.close, 40)
up = fast > slow
turned_up = up & !lag(up, 1)
turned_down = !up & lag(up, 1)

run = bars_since(!up, start=first)
level = value_when(turned_up, m.close, start=first)
peak = max_since(turned_up, m.high, start=first)
on = bars_since(turned_up, start=first) < bars_since(turned_down, start=first)

entry(on & run >= 3 & m.close > level)
exit(m.close < peak * 0.99 | turned_down)
stop_loss(0.004)
stop_trail(0.003)
```

### A carried variable written as it is

When none of the four shapes fits (a hand-made trailing line, a filter that reads its own last value, a flag with its own rules, `ta.sar` written out), write the variable as a `carry` line (since 2026-12-19). `prev.name` is the line's value one bar before, `prev(name, k)` k bars before (1 to 8), and `from` is what `prev` reads on the first bars, where there is no bar that far back (Pine's initial value of the `var`).

```digscript
market(fx, frame = h1)

# var float line = na; line := close > line[1] ? max(line[1], low - 0.1) : low - 0.1
carry last = m.close from m.close
carry line = if(prev.last > prev.line, max(prev.line, m.low - 0.1), m.low - 0.1) from m.low - 0.1
# var int run = 0; run := close > open ? run + 1 : 0
carry run = if(m.close > m.open, prev.run + 1, 0) from 0

entry(run >= 2 & m.close > line)
exit(m.close < line)
stop_loss(0.01)
```

Rules to keep:

- Inside a `carry` line, what depends on `prev` or on another line is worked out with the values of the same bar only: arithmetic, comparisons, `&` `|` `!`, `if`, `max`, `min`, `abs`, `clip`, `is_known`. `rolling_mean(prev.x, 5)` is refused; write `rolling_mean(x, 5)` outside the line. A part that reads no carried value (`rolling_max(m.high, 10)`) can stand inside a line.
- A line reads the lines above it at the same bar by name, and any line a bar before through `prev`.
- An unknown bar stays unknown and is carried: `prev` reads the bar before whether it is known or not. `lag(m.close, 1)` is unknown on the first bar, so a line that tests it there is unknown from then on while it reads its own `prev`. Read the last close through its own line (`carry last = m.close from m.close`, then `prev.last`). Pine treats `na` in a comparison as false; here it is unknown, so say where the two can differ.
- Pine's `var x = na` with `nz(x[1], start)` is `from start`.
- A script with a `carry` line can be tried, varied and searched, but not bound to live signals yet (the same as `stop_trail`): say so before porting.

"Since my entry" is the bar of the signal only when every signal opens a position: a signal that comes while a position is open moves the event but not the position. Say so when the Pine reads `strategy.position_size` or `strategy.opentrades`.

## 4. Does not move (say so, do not approximate silently)

- `var` with `:=` whose next value passes its last one through a function of earlier bars (`ta.ema(x[1], n)` of the variable itself inside its own update), or that is updated inside a loop or only on some orders' fills. The other carried variables move as `carry` lines (section 3), for trials only.
- `for` / `while`, matrices, maps, user types. A short loop of fixed length can sometimes be unrolled with `lag`.
- Arrays: read what the array is for before saying it cannot move (the shapes below were counted in 50 public scripts; most of the arrays in them are tables of zones or numbers, which cannot).
  - Arrays of drawn objects (`box`, `line`, `label`, `linefill`), of strings and of colours (`array.new<box>()`, a table of names, a list of messages) only keep what is drawn or shown. Drop them with the drawing, and say so. If the script reads a drawn object back (`box.get_top`, `line.get_y1`) to decide an entry or an exit, it is not drawing only: say it cannot move.
  - The last k values of an event (`array.unshift(arr, x)` then `array.pop(arr)`, or `push` then `shift`, with `array.get(arr, 0)` and `array.get(arr, 1)` read back; k up to 8): `value_when(event, x, start=first, nth=1)`, `nth=2`, … The newest is `nth=1`. Before the k-th event the value is unknown (Pine's array holds `na`).
  - A ring buffer of the last n prices that is sorted to read the middle one: `rolling_median(x, n)`.
  - A numeric array filled and read in a loop (a table of zones with their top, bottom and state; correlations by lag; price bins): not a function here. Say so; do not try to unroll it.
- Anything reading `volume` (`ta.vwap`, `ta.mfi`, `ta.obv`, `ta.vwma`): currency bars have no volume.
- Limit and stop entries, and quantities in money or percent of equity.
- Pyramiding (`strategy(pyramiding = n)` with a repeated `strategy.entry`) and partial exits (`strategy.close` / `strategy.exit` with `qty` or `qty_percent`) move to `add(cond, qty, max_lots)` and `scale_out(cond, qty)`, which a trial and the watching of signals follow (a mark that sends orders is refused for them yet). Say what changes: `qty` here is a multiple of the **first entry** (1 = the first entry, 0.5 = half of it), never a share of what is left; each `scale_out` fires once in a trade and takes the oldest lot first; the stops of Pine's `strategy.exit` apply to the entry they name, which is `stop_loss` / `take_profit` of each lot (use `stop_loss_all` / `take_profit_all` for a level of the whole position, from the average entry). Whether Pine's `qty_percent` is a share of the position or of the entry was not checked: write the number that gives the same quantity in the first-entry multiple and say so.
- Drawing and alerts (`plot`, `plotshape`, `bgcolor`, `label`, `alert`): drop them and say they were dropped.
- `input.bool`, `input.string`, `input.source`, `input.timeframe`: fix one value into the script and say which.

## 5. Write, check, try

1. Write the script. The first line is `market(fx, frame = …)` with the Pine chart's timeframe; leave the pair out unless the user names one. Each side needs an `entry` and at least one way out.
2. `strategy_check` until the diagnostics are empty. With `help: true` it returns the reference: read it before a function not in the table above.
3. `qql_run` with kind `fx_trial` and the script inline (the example `fx_trial_of_a_script` of `qql_examples`; more in the skill `qql-fx`). Give the user `page_url`.
4. Report: the script, the list of group 2 and group 3 items met, and the count of trades. Ask the user to compare the dates of a few trades with TradingView's list. Do not call the result good or bad.

## 6. Save

Only when the user asks, with `strategy_save` after showing the script. Put the differences from the Pine in the `description`.

## Never

- Do not paste a published Pine script into a description or a name. The user's paste stays in the conversation.
- Do not open, install or drive TradingView.
- Do not claim the result equals TradingView's.
- Pine's `strategy.entry(..., limit = price)` / `stop = price` (limit and stop entries) are `entry_limit(offset, from = mid, bars = n)` / `entry_stop(level, bars = n)` (trials only; the level of a stop is a number expression read at the decided bar's close, e.g. `swing_price(...)`; a limit is placed `offset` (a ratio) away on the favourable side of `from`, not at a price). A strategy that runs on every tick (`calc_on_every_tick = true`) or reads a still-forming bar is `intrabar()`: the rules are judged at each minute with the frame's bar made so far (trials only; one entry per bar per side, filled at the next minute's open). Say that both are trials-only and that fills at the level are assumed (known-limits R59, R61).
