---
name: strategy-edit
description: Edit a saved QuantsDig Strategy for the user from start to end. Read it, change its DigScript, check it, test it (a Preview for Japanese equities, an FX trial for currency pairs), vary its values, show the results and save it as a new version once the user approves. Use when the user asks to change, tune, fix or review a Strategy, or to make a new one.
---

# Editing a Strategy

The user asks in their own words ("make the stop tighter", "why does it not buy", "try a shorter average"). Do the steps below yourself and tell them what changed and what it did to the result. Ask only what the steps cannot answer.

## 1. Read

- `strategy_list` without arguments gives every saved Strategy and version without the scripts (ids, names, descriptions) and the data's days; with the Strategy's id (and a version) it gives that one with its `script`. Read briefly first, then the one to work on. Work from the latest version unless the user names one.
- `feature_list` gives the saved 分析指標 a script may call by name.
- What a screen, a word or a setting means: `handbook_search`, then `handbook_read`. Do not answer from memory when the handbook can be read.

## 2. Change

- Change only what the user asked for. Keep the rest of the script as it is, comments included.
- The language is DigScript. `strategy_check` with `help: true` returns its reference (fields with units, operators, declarations, roles and every function with an example). Read it before writing a function you have not used in this script.
- A value the user may want to tune is a parameter line (`$name:value`), not a number inside an expression.
- In a currency script, a value that is made from its own value of the bar before is a `carry` line: `carry name = expression from first`, read with `prev.name` (the skill `qql-fx` has the rules). Adding one makes the Strategy a trial-only one: it can no longer be bound to live signals. Tell the user before you add it to a Strategy that is bound.

## 3. Check

- `strategy_check` with the changed definition. Each diagnostic has a code, a message, the `line` and `column` (from 1) and that line's text. Fix every one and check again: an empty list means it can run.
- Do not show the user a script that does not pass.

## 4. Test

- Japanese equities: `strategy_preview` with the definition inline, the period inside the data's days and the conditions named in the call (copy `settings` from `strategy_list`). Run the version before the change with the same conditions too, so the two can be compared.
- Currency pairs: `qql_run` with kind `fx_trial` and the changed script as `"strategy": {"definition": {"script": "..."}}` (the example `fx_trial_of_a_script` of `qql_examples`; more in the skill `qql-fx`). Run the saved version too, as `"strategy": {"id", "version"}`, with the same period and slippage.
- More than a quick look (windows, overfitting, many instruments): the skill `qql-strategy-testing`.

## 5. Vary values

- A few sets of parameters: `strategy_preview` with `parameter_sets` (up to 20).
- Many values of a currency rule: `qql_run` with kind `fx_trial_vary`. `qql_cancel` lists the sweeps going and stops one.
- Say how many sets were tried. The best of many is partly luck.

## 6. Show the result

- Compare before and after on the same period and conditions: return, drawdown, the number of trades. `strategy_details` reads the trades, orders and decisions of a Preview.
- `qql_results` lists the runs made before (newest first) and gives one run's query back: look there before running the same query again, and to compare with what was tried earlier.
- `qql_run` returns `page_url`: hand the user that link rather than restating rows. `qql_chart` returns a chart as an image.
- Say plainly when the change made it worse or made no difference.

## 7. Save

- Saving is the user's decision. `strategy_diff` gives what changes against the saved version (the lines, the parameters' defaults): show it with the comparison, and call `strategy_save` only after they say yes.
- With the Strategy's id it adds the next version and removes nothing. Use `replaces` only when the user asks to overwrite.
- Write the `description` so that a later reader knows what was changed and on what evidence (period, conditions, result).
- A client connected read-only has no `strategy_save`: give the user the script to paste into the Strategy screen instead.

## Never

- Do not order, set an automatic mark, fetch data or change keys: there are no tools for them, and the user does them on the screen.
- Do not read the Data Plane with your own scripts. Results come from the tools.
