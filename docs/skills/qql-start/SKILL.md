---
name: qql-start
description: Start here before the first QuantsDig tool call in a conversation. The order of the first calls, the three smallest queries to copy, the fields that are easily confused, and how to hand a result to the user.
---

# Starting with QuantsDig

QuantsDig (Quants Dig Studio) researches Japanese equities and currency pairs (FX) on the user's own data. Every free search of the data goes through `qql_run`. Never read the data files yourself.

## The first calls, in this order

1. `strategy_list`: the data range (`data.first`, `data.last`, `data.buyable_from`), the saved Strategies with their versions (ids, names, descriptions; name one Strategy by its id for its script and parameters), and the Settings. Choose `from` / `to` inside that range and a listed version.
2. `feature_list`: the user's saved 分析指標 (formulas with names). Call one by name inside a Strategy or a QQL expression, for example `rsi(s, Period=14)`, instead of pasting its formula.
3. `qql_examples`: worked queries to copy into `qql_run`. Pass `kind` to get one kind only, with `reference`: that kind's whole grammar (every key, function and limit). Read it before writing a kind for the first time; `qql_run`'s own description only names the kinds. It needs no running Service.

If a tool says the Service is not running, run the start tool and call again.

## The three smallest starts

Copy one from `qql_examples`, change it, run it:

- kind `feature`: examine an indicator (IC and quintiles).
- kind `condition`: compare a condition with same-day random instruments.
- kind `portfolio`: try the whole trading over windows.

## Handing over a result

Every `qql_run` result has `page_url`: the page where the screen draws the saved result with its charts. Give the user that link rather than restating the rows.

Report what was tried, not only the best. When you pick the best of many runs, say how many runs there were.

Do not attach labels such as good or bad to a result. Give the figures and what they are of.

## Easily confused

- `initial_cash` is the test account's cash. `settings` (`target_gross_budget_jpy`, `minimum_purchasable_lots`) only decide which instruments may be bought (a minimum lot within the budget). They are not the cash. A `portfolio` query and `strategy_preview` must name them in the call. Nothing is read from the Service's data settings, and leaving them out is refused.
- `sessions` count trading sessions, not calendar days: 245 is about one year.
- Windows longer than their spacing overlap, so overlapping windows are not independent tests. Only about period ÷ sessions of them are.
- `withholding_tax` omitted in a `portfolio` query means false, not the Settings' value. `strategy_list` shows `settings.withholding_tax`.
- A refusal's message says what to change. An unknown Strategy or version lists the saved ones.

## Rules that hold everywhere

- A value after the decision day can only be aggregated. A column, a filter or a grouping key that reads it is refused (`QQL_LOOKAHEAD`).
- `strategy_save` adds a version and stands for the screen's save confirmation: have the user approve it before calling.
- The results are computed from the user's licensed data. Do not publish them or pass them to other services.

## Where to go next

- A table of decision day × instrument, with columns, filters and aggregations: the skill `qql-search`.
- Judging an Entry or an Exit, or running a Strategy as an account: the skill `qql-strategy-testing`.
- Currency pairs (kinds `fx_search`, `fx_trial`, `fx_trial_pairs`, `fx_trial_vary`): the skill `qql-fx`.
- Data a provider added (and the policy rates, ECB reference rates and CFTC reports once moved): `{"kind": "series_catalog"}` lists the relations and their fields; `{"kind": "series_rows", "relation", "entity", "as_of"}` reads one entity's rows as they were readable at `as_of` (the handbook's chapter 08-qql, read with handbook_read, has the section).

A client that does not load skills reads a skill's text with `qql_examples` and `skill` (its name).
