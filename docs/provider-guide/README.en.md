<!-- i18n: source=README.md sha256=fd6a9a5c16c8 -->
# Build your own provider

English edition of [README.md](README.md). The Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when the Japanese changed after this text was written. Some sentences you will meet are still in Japanese: the messages of the QuantsDig Service itself (for example the errors of QQL), the sample providers' own code comments, the main source tree's documents that the samples point to, and the default output of the checking tools (add `--lang en`, see step 3 of section 3).

QuantsDig leaves the dealings with brokers, exchanges and market-data vendors to separate programs called **providers**. A provider is a small program that only speaks JSON in a fixed form, and you can write and add your own. This document is the entrance to how to write one.

- The full specification: [docs/spec/provider.en.md](../spec/provider.en.md) (Provider Spec, English edition of the parts you need first; the rest is in [provider.md](../spec/provider.md), in Japanese). If this document and the specification differ, the specification is right.
- The document to hand to an AI (Claude Code, ChatGPT and others) when you have it write the provider: [AI.en.md](AI.en.md)
- A template (read-only): [examples/provider-template/](../../examples/provider-template/README.en.md)
- A mock provider that speaks orders too, and the checking tools: [examples/provider-mock/](../../examples/provider-mock/README.en.md)

## 1. How it works

```
QuantsDig (Service)  ⇄  provider (your program)  ⇄  the broker's API or gateway
        one JSON per line (standard input and output)
```

- QuantsDig starts the provider as a child process, writes requests to its standard input and reads answers from its standard output. Any language will do.
- QuantsDig does not change its behavior by the name of a company. It looks only at what the provider declares it can do in `spec`.
- Keys and logins are between the provider and the company. QuantsDig keeps a key only when the person has typed it on the screen into a field the declaration marked `kind: "secret"`, and it hands that value to that provider at `hello` and nowhere else.

## 2. Choose the stage

Start with **read-only**. Add orders only after the reads are confirmed correct on a real account.

| Stage | What it does | What you need |
| --- | --- | --- |
| Read | List accounts, balances, positions, orders and fills | The three functions of the template |
| Market data | The current price (`market.snapshot`, `market.quote`), history (`market.history`) | Specification §3.2, §3.3, §4.4, §4.5, §7, and the terms declaration §9 |
| Data that belongs to no market | A series of a shape you decide (the `data.datasets` declaration and `data.read`). You declare the key, the period and the type of the values, and QuantsDig makes a place of that shape and takes the data in | Specification §3.4, §4.8, the terms declaration §9. Samples: [examples/provider-series/](../../examples/provider-series/README.en.md) (read-only; includes publication delays and corrections; [pit_check.py](../../examples/provider-series/pit_check.py) checks from the outside whether the output of the provider you wrote has future information in it) and `mock.series.d1` of the `mock`. The three points that are easy to forget are written in the sample's README |
| Series of daily bars | Instrument code, day, four prices, volume and adjustment factor, passed by the "Data that belongs to no market" path above | The sample is [examples/provider-synth-bars/](../../examples/provider-synth-bars/README.en.md) (read-only; made-up instruments and made-up values; includes publication delays, corrections, a day with no prices and a day with only a volume). When you have built one, run the same conformance check as above |
| Series of one exchange rate a day | Currency pair, day and yen per dollar, passed by the "Data that belongs to no market" path above. A day with no value (a holiday) is passed as a row with empty `fields` | The sample is [examples/provider-synth-usdjpy/](../../examples/provider-synth-usdjpy/README.en.md) (read-only; made-up values; includes publication delays, corrections, a holiday and a value said again). When you have built one, run the same conformance check as above |
| Orders | `orders.place`, `orders.cancel` | Specification §4.3, §4.6, §5, and idempotency (never send the same `client_id` twice) |

A provider that sends orders moves real money when it is wrong. Check the shapes with the mock (`mock`) and the checking tools, and try it first on the company's demo or paper account if there is one.

### Passing a file of your own (CSV and the like) as a series: the publication time

If you pass a file you have (a CSV, an export from a spreadsheet) as a series, **whether you know the publication time of each row, `published_at` (when the source published that value)**, decides from when QuantsDig lets the row be read (specification [data.md](../spec/data.md) 4.23).

| A row of the file | What to do | From when it can be read |
| --- | --- | --- |
| The publication time is known (it is in the file, or a document of the source fixes it) | Put it in `published_at` as a UTC RFC 3339 time (`2026-03-03T08:30:00Z`). If it is written in Japan time, turn it into UTC | From that time (for past data and for the ordinary intake alike). It shows up in a read at a given point in time |
| The publication time is not known | **Do not guess one** (the end of the observation day, 17:30 every day, and the like). Leave out `published_at` (specification [provider.md](../spec/provider.md) 4.8). `pit_check.py` reports a suspected guess as a note in C6 | As below. Past data does not show up in a read at a given point in time |

How a row with no publication time is read (a fact: what QuantsDig does now):

- **When it is taken in as past data** (rows before the intake of that dataset has once reached its end, and rows read again for a period you give): it is stored, but it does **not show up in a read at a given point in time** (`as_of` of `series_rows` in QQL, `import alt` in a Strategy). A `series_rows` that gives no point in time returns all the rows it holds.
- **What you go on taking from now on** (the ordinary intake after the intake has once reached its end): it can be read from the time it was taken in. It does not show up in a trial at a point in time before that.
- **A provider that gives a continuation mark (`next_cursor`)** is asked only for the continuation by the next intake. The rows with no publication time stored by an earlier intake do not come again, so they stay unreadable. **A provider that gives none** (one that reads the whole file each time, for example) is asked again by the next intake from the last period it gave (`period_from`; if it returns an earlier period, the intake batch that holds that answer is refused with `PROVIDER_BAD_ANSWER`, so return only the periods asked for). The rows with no publication time of the period asked again are added as new rows and can be read **from the time that intake received them** (they do not show up at an earlier point in time). Returning the same value again adds no row, and a different value can be read from the new time of receipt. If you give a continuation mark, the previous period is not asked again and the same rows do not overlap.
- There is no way, for now, to make past data with no publication time readable by a record of publication dates or by `publication.lag` (the specification says "display only for now; the way to choose is not implemented"). **If you want to use it in a past trial, the only way now is to put the publication time in the row.** If you do not know it, treat the row as one that cannot be used in a past trial.

At the end, `pit_check.py` prints "can it be used in past trials" **apart from** the verdict of the checks. "No failure" means that no suspicion of looking ahead was found; it does not mean that the rows can be read in a past trial. It prints the number of rows with and without a publication time, and how the rows without are read (the verdict and the exit code do not change).

When you start from the sample, replace the `SOURCE` (10 lines) of `examples/provider-series/provider.py` with code that reads your file. If the place of the file is set by an environment variable, write its name in `env_pass` of `provider.json` (QuantsDig passes nothing but `PATH`), and give `pit_check.py` `--env-pass <name>` (or `--provider-json`) too.

### When QuantsDig does not use a series, and when it refuses an answer

A series you declare with `data.datasets` is **not taken in unless the declaration and the answers are in the form QuantsDig accepts**. What happens differs by whether the declaration or the answer is wrong. (In both cases the verdicts of QuantsDig are fixed in one [table of verdicts](../../crates/qrp-cli/tests/golden/provider_data_verdicts.json), and the test of QuantsDig and the test of the kit read the same table.)

**When the declaration does not fit: the dataset is "not used" (a request to take it in is refused with `409` and a code; nothing is taken in)**

| Code | What is not used |
|---|---|
| `SHAPE_NOT_USED` | a `shape` other than `series` |
| `ENTITY_NOT_USED` | an `entity.kind` other than `instrument`, `fx_pair`, `currency`, `market`, `custom` (`equity` and the like are not used) |
| `PERIOD_NOT_USED` | a `period.kind` other than `date`, `time` |
| `FIELD_TYPE_NOT_USED` | `fields` is empty, or a `type` other than `decimal`, `integer`, `string`, `boolean` (`float`, `number`, `x-…` are not used; an item whose `name` or `type` is not a string is not counted) |
| `AVAILABILITY_NOT_USED` | a `publication.availability` other than `next_day`, `instant` (omitted means `next_day`) |
| `NAME_NOT_USED` | a provider name with anything but lowercase letters, digits, `-`, `_`, or one of `jquants`, `jpx`, `boj`, `ecb`, `cftc`, `bis` (the names of the sources QuantsDig reads itself); a dataset `id` with anything but lowercase letters, digits, `.`, `_` (and not starting or ending with `.`); a `schema_version` of 0; a field `name` with anything but lowercase letters, digits, `_`, one that appears twice, or one that is the name of a column QuantsDig adds (`entity`, `usable_from`, `period`, `period_end`, `published_at`, `fetched_at`, `batch`) |
| `ACCESS_NOT_GRANTED` | an `access` that is not `GRANTED` (the `access` of `spec.data` when the dataset has none) |

An item whose `id` or `shape` is not a string is not counted as a dataset at all (`404 DATASET_NOT_FOUND`). And unless `terms.storable` is `YES` or `CONDITIONAL` (not declared, `UNKNOWN`, `NO`), taking it in is refused with `409 TERMS_NOT_STORABLE`. `UNKNOWN` is a correct declaration, but QuantsDig does not store until you replace it with what the terms you read say.

**When an answer does not fit: not one row of the batch that holds it is taken in (`502 PROVIDER_BAD_ANSWER`)**

If any one row of one answer of `data.read` hits one of the following, **all the rows of the batch of the intake that holds it (up to 20 `data.read` calls in one batch) are thrown away** (the rows taken in by earlier batches stay). `rows` is not an array. `entity` is empty or over 200 bytes. `period` is not of the declared kind (`YYYY-MM-DD` for `date`; UTC RFC 3339 ending in `Z` for `time`). A `period` outside the period asked (`period_from` or later, before `period_to`). A `period_end` before the `period`. A `published_at` that is not UTC RFC 3339. `fields` has a field that is not declared. A `decimal` that is not a **string** of the form `-?digits(.digits)` (a JSON number, `1e5`, `NaN`, `.5` are refused). An `integer` that is not a string of the form `-?digits` (in the range of 64 bits). A `string` that is not a string. A `boolean` that is not a boolean. A `next_cursor` that is not a string (empty or over 4096 bytes is refused too). A `complete` that is not a boolean. A `complete` that is false with no `next_cursor`. No value (omitting the field, `null`) is accepted. Rows outside the period are refused only when QuantsDig asks with a period (reading again by hand, or the continuation of a provider that returns no cursor); an intake with no period passes.

**What the kit stops and what it does not**

- **`conformance.py --readonly` alone does not see the mistakes of the answers** (it reads rows only with a `--mock` peer; the `PART` line says so). Passing a value as a JSON number, a row with a field that is not declared, a wrong form of `period` or `published_at`, and a `terms.storable` that cannot be taken in (`UNKNOWN` and the like) all pass with `--readonly` alone. **When you have built a series, run `pit_check.py` too.** C0 **fails** when the form of the answers is one QuantsDig refuses. But when `terms.storable` is a value that cannot be taken in (not declared, `UNKNOWN`, `NO`), it is **not a failure: only a "note" line is printed**, and QuantsDig does not take the dataset in as it is. Even with no failure, read the note lines of C0.
- `pit_check.py` hands the provider nothing of the environment but `PATH` (and `SystemRoot` on Windows; as QuantsDig does when it starts one). An implementation that changes its behavior by an environment variable, or reads a key from one, is checked in a behavior different from the real one unless you add `--env-pass NAME` (any number) or `--provider-json provider.json` (it passes the names in `env_pass`); a pass without them is not necessarily the behavior in the environment QuantsDig gives.
- Check 12 of the conformance runner `conformance.py` (the declaration; the rows only with a `--mock` peer) and C0 of `pit_check.py` (the declaration, and the form of the answers read) fail **only what is "not used" or "refused" above**. The kit never fails what QuantsDig accepts. When the kit fails something, the message carries the code of QuantsDig (`FIELD_TYPE_NOT_USED` and the like).
- When `terms.storable` is a value that cannot be taken in, `pit_check.py` says so as a note of C0 (not a failure, because `UNKNOWN` can be a correct declaration). An implementation that returns rows outside the period is a note of C0 as well.
- **Before you paste the output of a check (including the lines of the provider's standard error) to an AI or into an issue, look yourself for a secret left in it (a key, a password, a cookie, a `user:pass@` put into a URL).** The checks hide (`conformance.py` fails on) only the lines with a word such as `password`, `secret`, `api key`, `token`, `Authorization`, `Bearer` or `Cookie` **followed by a value-like string** (a line with the word alone, such as "token expired", is left alone), a `user:pass@` inside a URL, or the value of a passed environment variable (for a key-like value of 12 characters or more, its first and last 6 characters too). If the `provider.json` next to the command declares `params` of `kind: "secret"`, `conformance.py` also hands a made-up key in hello and fails if that value (or its first or last 6 characters) shows up in the standard error (hand none with `--no-secret-probe` if the provider connects out with a key it is given). A key in another shape (cut short, written in parts, or a value of lower-case letters only after a space) can be missed.
- What the kit **cannot see**: a change that disagrees with the declaration taken in before (changing the order or the types of `fields`, or `entity.kind`, without raising `schema_version`; it is refused with `DECLARED_SCHEMA_CHANGED`, and what has been taken in is known only to the storage of QuantsDig); a Data Plane whose encryption setting does not fit (`SEALING_OFF`); the pace of intake (`rate_limit`); the real values of the source, and the person's confirmation of the terms of storage on the screen.
- The table of 20 deliberate mistakes (14 of the declaration, 6 of the answers), with what QuantsDig does and what the kit says of each, is in "When a mistake is made on purpose" of [examples/provider-mock/README.md](../../examples/provider-mock/README.md).

**Where the rows taken in go**: into a series of the declared name (`<provider name>.<dataset id>.v<schema_version>`), which you read with the `series_catalog` and `series_rows` of QQL, and from the expression of a Strategy with `import alt` (shut in the distributed builds). **They are not yet connected to the paths where a calculation reads prices (daily bars) or exchange rates (dollar-yen)**: passing a series of daily bars or dollar-yen does not replace the intake QuantsDig has built in.


## 3. Steps to build one (read)

**If you only pass data (a series), start from `provider-series`** (not from the template that reads accounts). Copy `examples/provider-series/` to your own working place, and replace the `SOURCE` (10 lines) of `provider.py` with code that reads your data. Besides `conformance.py --readonly` in 3. below, run `pit_check.py` too (section 2, "Passing a file of your own"). For a series of daily bars or of exchange rates, start from the samples in the table of section 2. Steps 1. and 2. below are for a provider that reads accounts.

The name of the sample is `my_series_provider` (`_`, not `-`: as said above, a name with `-` cannot be written in `import alt`). When you copy it and give it your own name (for example `my_daily`), make these the same name. (1) `name` in `provider.json`. (2) `NAME` in `provider.py` (the name it gives as `provider.name` in `hello` and `spec`; the conformance check points out a difference from `provider.json`). (3) The name of the folder you put it in (`…\providers\my_daily\`). (4) The path to your own file in `command` of `provider.json` (`…/providers/my_daily/provider.py`). (5) The name of the place the rows are taken into, `my_daily.<dataset id>.v1`: write the same characters in `"relation"` of QQL and in `import alt my_daily.<dataset id>.v1 key <key> max_age none as f` of a Strategy. `quantsdig provider data my_daily …` and the lines of `provider-data-follow` use this name too.

1. Copy `examples/provider-template/` to your own working place.
2. In `provider.py`, replace the three functions marked `★ここを書く` ("write here": `read_accounts`, `read_balance`, `read_positions`) with code that calls the company's API. Decide `NAME` and `VERSION`.
3. Run the check. Fix until it ends with a pass line (the tool prints in Japanese by default: `適合: 落ちた検査なし`; with `--lang en` it prints `Conformance: no check failed`). In the output, a SKIP line saying `対象なし` ("not applicable") means the checks of a feature you did not declare (accounts, orders and so on) were not run. `PART`, and the last line `ただし実データの検査は未実行` ("but the checks against real data were not run"), mean the form of the declaration was checked and the rows you fetched were not looked at (the rows are checked only against the `--mock` counterpart). Neither is a failure, and neither confirms that the values you fetched are right. The exit code differs between the tools: `conformance.py` exits 0 even with a `PART` (1 only when a check failed), and `pit_check.py` exits 2 when something was "unchecked" (1 with `--strict`). Run with no arguments (the bundled sample is the counterpart; it has one key, so C3 is unchecked), `pit_check.py` exits 2. That is not a failure.

   ```
   python3 examples/provider-mock/conformance.py --readonly -- python3 <your provider.py>
   ```

   When you need English output, add `--lang en` to the checking tools (`conformance.py`, `story_check.py` and `pit_check.py`), for example `python3 examples/provider-mock/conformance.py --lang en --readonly -- python3 <your provider.py>`. The sentences become English; the order of the lines and the exit code are the same (the default is Japanese).

   On Windows, read `python3` in this guide as `python` or `py -3` (`python3` can be the entrance to the Microsoft Store and may not run). On a Windows with several Pythons, `py -3` is not always the newest one (it can point to an old version and stop with "3.9 or newer is needed"). Look at the list with `py -0` and name the version, such as `py -3.14`.

   The output of the checking tools (`conformance.py`, `story_check.py`, `pit_check.py`) is UTF-8. It reads as it is on the screen. **When you write it to a file**: in PowerShell 5.1, first run `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` and then run the tool (otherwise Japanese is garbled). In cmd, `>` is fine as it is (the bytes written are UTF-8).

   This check really starts your provider and reads the accounts. A check run with `--readonly` never sends an order (`orders.place`, `orders.cancel`). A provider that declares order features fails the `--readonly` check (so that nothing which can order is checked while connected to a real account).
4. Put it in QuantsDig (section 4 below. **You need the QuantsDig application itself**; the kit alone does not get you there).

## 4. Put it in QuantsDig (you need the QuantsDig application; the kit alone does not get you there)

1. Make the place for it. In the distributed build (the Windows app) it is `%LOCALAPPDATA%\io.github.quantsdig.studio\home\data\providers\<name>\` (if you installed it in the days of a previous name, the `home\data\providers\<name>\` of the folder in `%LOCALAPPDATA%` whose name begins with `io.github.` and ends with `.quantsdig` or `.qrp`). For QuantsDig run from the command line it is `~/.qrp-rs/data/providers/<name>/` (on Windows `%USERPROFILE%\.qrp-rs\data\providers\<name>\`; if you set the environment variable `QUANTSDIG_HOME`, there instead of `~/.qrp-rs`; the app does not read this variable). The folder name is the same as `name` in `provider.json`. `name` is 1 to 32 characters of lowercase ASCII letters, digits, `-` and `_`. **If the series is to be read by `import alt` of a Strategy, use `_` and not `-` in the name**: the notation of `import alt` does not accept a `-` in the name of the place the rows are taken into (`<name>.<dataset id>.v<schema_version>`). `series_rows` of QQL reads a name with `-` too. If you change the name, the name of that place changes too.
2. Put `provider.json` and your program there. In `command` of `provider.json`, write both the program to run (such as `python3`) and your own file as **absolute paths**. The child process QuantsDig starts gets only `PATH` and (on Windows) `SystemRoot`, and its working folder is not decided. The `PATH` of a QuantsDig started automatically at login can be shorter than your terminal's (a Python installed with Homebrew on a Mac is in `/opt/homebrew/bin`, which is not in it; on Windows `python` can hit the Store's fake that only shows a notice). Inside your program too, never open a file by a relative path. `version` must be exactly the same string as the one your program answers at `hello` (if they differ, it does not connect). `name` must match too.
3. Open "Data settings" → "View providers" on the QuantsDig screen. The Providers section is far down the Data settings page (you can jump to it from "Providers" in the table of contents at the top). If you put the folder there while QuantsDig is open, it is not counted in "Providers placed" just by being put there; press "Reload" (再読み込み) in the window and it is counted. The order is "View providers" → "Reload" → "Details" (詳しく) of the list. Even when the screen is in English, the inside of this window is still in Japanese: the states (承認済み = approved, 未承認 = not approved, 接続中 = connected) and the buttons 再読み込み, 詳しく, 読んで承認する (read and approve) and 接続確認 (connection check). The count line outside the window is in English. The list also shows the bundled providers (such as gmo-fx) as "unapproved" until they are approved. Choose yours, read the start command and the fingerprint, and **approve**. The approval is for the bytes of that `provider.json`. If you rewrite it later it goes back to unapproved.
4. Fill in the fields for the destination or the key, if there are any, and save. The "Check connection" button does not appear until you approve (the detail of an unapproved provider has only the "read and approve" button). After the approval it appears; press it and read the result (whether `hello` passed and whether `spec` could be read). "Check status", which you can also see before the approval, is a different display: a list of the facts of the present state. From the command line: `quantsdig provider status <name>` and `quantsdig provider doctor <name>`. The detail shows "Checked on a real account: no (paper only)". This means QuantsDig has no record of having checked that provider on a real account, and today it shows so for every provider. Which account your provider is connected to shows in `env` of the account list.
5. On the "Accounts" screen, register the provider's account as a QuantsDig account. Before the registration you pass the "confirm before reading" window twice (before reading the account list, and before reading a sample of the balance). The stage at registration is fixed at 1 (read); you change it after the registration. With the template as it is, the account appears as "the template's account" marked [simulated] (because `env` is `SIMULATED`). When you connect your own account, set `env` to the fact (`REAL` for a live account, `PAPER` for a company's demo). The template returns cash only, not buying power or net liquidation value (add them in `read_balance` if you return them).

6. **A provider that passes a series takes the series in, instead of registering an account in 5.** With QuantsDig running (`quantsdig start`), and the provider approved and connected, type these in order. The screen has no way to take a series in.
   ```
   quantsdig provider data <name>
   quantsdig provider data <name> <dataset id>
   quantsdig provider data <name> <dataset id> --yes
   ```
   The first line lists the datasets the provider declared (the place they are taken into, `<name>.<dataset id>.v<schema_version>`, and the fields; for a declaration QuantsDig does not use, the reason). The second prints the plan of the intake only (it asks the provider for nothing and stores nothing: the conditions of storing, the number of rows already taken in, and so on). The third is the intake itself, and when it ends it prints "取り込んだ" (taken in), the place, the number of requests, the rows added, the rows not added because the value was the same, and the rows with no publication time that are not read. The last number is the rows that, as said under "Passing a file of your own" above, do not show up in a read at a given point in time. Add `--yes` only after you have seen the plan. For a dataset whose `terms.storable` is `CONDITIONAL`, add `--terms-ok` too, after you have read the conditions. To read a period again, add `--period-from` and `--period-to`. The API is `POST /api/providers/<name>/data` and passes the same checks.
   - **On the Windows app, typing just `quantsdig` finds nothing** (the installer does not add it to PATH). With the app open (the app runs the Service), paste this into PowerShell as it is. It points `QUANTSDIG_HOME` at the app's home for that window only and calls the program by its full path. The command looks for the port of the Service in the record kept in the home, so with a different home it says that it found no QuantsDig home. The other commands (`stop`, `start`, `status` and the rest) are the same: typed without the variable they say `not installed` or the like, and the app's Service is not stopped (when `stop` answers that nothing is running, it also says which home it looked in). To stop the app's Service, use "終了" (quit) in the menu of the icon in the notification area, or set `QUANTSDIG_HOME` in this window and then type `stop`. Do not type `quantsdig install`: it makes another home beside the app's. The last line only shows the status of your providers.
     ```
     $app = "$env:LOCALAPPDATA\io.github.quantsdig.studio"
     $mark = "$app\home-in-place"
     $env:QUANTSDIG_HOME = if (Test-Path "$app\home") { "$app\home" } elseif (Test-Path $mark) { "$env:LOCALAPPDATA\$((Get-Content $mark -Raw).Trim())\home" } else { "$app\home" }
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider status
     ```
     The place of the home is the same as in 1, and it is chosen in the same order as the app chooses it: (1) if the app's own place (`…\io.github.quantsdig.studio\home`) has a home, that one, always; (2) if it has none, and a home is in the folder of an earlier name, that one; (3) if neither, the place of (1). For (2) the app writes the name of that folder in `home-in-place` (the app writes it again or removes it every time it starts), and the third line reads it, so you do not write an earlier name yourself. Reading `home-in-place` was checked on a Windows machine that was updated. The `…\io.github.quantsdig.studio\home` of a machine installed fresh has not been checked on a real machine yet.
     To type the three commands above **in the same window**, change the `quantsdig` part to the full path. Change `my-provider` and `my-dataset` to the name of your provider and the id of its dataset. In order: see the list, see the plan only, take it in for real. Type them one line at a time.
     ```
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider data my-provider
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider data my-provider my-dataset
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider data my-provider my-dataset --yes
     ```
   - **When you correct a value of an earlier period in the file**: a provider that returns no `next_cursor` (a sample that reads a file and returns it, for one) is asked, in the ordinary intake (the third line), only from the last period taken before, so a value corrected in an earlier period is not read again. A "rows added 0" in the answer does not say whether you corrected nothing or the earlier period was not asked (the answer's "checked range: from … only" is where what was asked begins; the Service's own lines are in Japanese). To check and read again, type these in order.
     ```
     quantsdig provider data my-provider my-dataset --check --yes --period-from 2026-03-03 --period-to 2026-03-04
     quantsdig provider data my-provider my-dataset --yes --from-now --period-from 2026-03-03 --period-to 2026-03-04
     ```
     Replace `my-provider` and `my-dataset` with the name and the dataset id of your source, and the dates with the periods you corrected (`--period-to` does not include its period, so it is the day after the last one). **On the Windows app, call `quantsdig` by its full path, as in the Windows item above.**
     The first line is a check. It asks the provider and compares the values now with the ones taken in, key by key, and prints how many are the same, differ, or are not here, with examples. **It stores nothing and does not move the progress of the intake.** With a period it reads only that period. **Without one it reads everything**: one request per about 2000 rows, about 1 minute for 100,000 rows and about 2 minutes 10 seconds for 200,000 (measured with synthetic values; it depends on the provider's speed). When something differs, the end of the answer gives the second line with the period filled in (`--period-to` does not include its period, so it is the day after the last one). With `--from-now`, the values read again are read from the time of the intake, so **the answers for earlier instants do not change**. A re-reading without it reads the values from their publication, so the answers for earlier instants in that period change. After the re-reading, the first line again gives "differ 0, not here 0". A row the provider no longer gives is not found by this check (it stays as a value taken in).
   - To take it in every day by itself, write `<name> <dataset id>`, one per line, in the file `provider-data-follow` in the QuantsDig home. Only what comes after you have run the first intake by hand to its end is taken automatically (specification [data.md](../spec/data.md) 4.23).
   - **What you read it with is QQL**: `{"kind": "series_catalog"}` shows the names and fields, and `{"kind": "series_rows", "relation": "<the place>", "entity": "<key>", "as_of": "<date>"}` shows the rows that could be read at that point in time (`qql_run` of MCP, `POST /api/qql/run` of HTTP; how to write it is in the handbook `docs/handbook/08-qql.md`, "Looking at the catalog and the rows of added data"). A Strategy expression reads it with `import alt` (shut in the distributed build).
   - A reply to one `data.read` times out after 30 seconds. For a large file or a slow API, cut it in pieces and continue with `next_cursor` (specification provider.md 4.8).

There is no way to rewrite the start command from the screen, the API or an AI. The person in front of that machine places it and approves it.

## 5. What to keep to

If you break these, it will not connect, or your own information will leak.

- Standard output carries JSON messages only. Logs go to standard error.
- **Never write keys, passwords, account numbers or market values in a log.**
- End by yourself when standard input closes.
- Amounts, quantities and prices are decimal strings (`"1234.5"`). Times are UTC RFC 3339 (`"2026-12-05T01:02:03Z"`).
- Leave out a field you could not get. Do not fill it with `null` or `0`. Write the reason in `unavailable`.
- A failure is `{"code", "message", "retryable", "needs_human"}`. Always write `retryable` (it will be fixed by waiting) and `needs_human` (a person's action is needed).
- Write only facts in the declaration (`spec`). Do not write "can" for what you cannot do. Do not guess the `env` of an account (`REAL`, `PAPER`, `SIMULATED`, `UNKNOWN`).
- Answer `hello` at once, without waiting to connect to the company. Refuse requests made before it has connected with `NOT_READY` (`retryable: true`).
- The provider keeps the company's call limits (per second and per minute) by itself.
- For the same `client_id`, never place a new order. When you do not know the result, do not quietly place it again.
- If the connection breaks after you handed an order to the company, answer with the order's `state: "UNKNOWN"`, not with the failure `CONNECT`. Use `CONNECT` only when it is certain that nothing was handed to the company.
- Even if the provider restarts, make it able to rebuild its record of orders from the company's order list (for orders in a group, from all the rows of the parent order). Write the orders the company deletes on expiry in `expires_at`.
- **The first order on a real account is placed by the user.** Never have an AI place a test order.
- Read the company's terms of use. The terms of API use, and whether the market data you took may be stored or shared, differ by company. A provider that distributes market data writes the clauses it read in `terms` (specification §9). Some companies forbid the use of programs made by a third party. In that case you cannot hand what you made to other people.

## 6. What QuantsDig promises

The points of specification §8 and §10.

- To start a provider it passes an empty environment, with only `PATH` and what the declaration names. It does not pass other keys QuantsDig holds (such as J-Quants).
- Account numbers appear on the screen only by their last digits, and never in logs, on the LAN, in the remote entrance, or in MCP (the AI).
- Orders are sent only when the person confirmed them on the screen. The AI (MCP) has no order feature.
- Even if a provider goes down, the results of the daily computation and the backtests do not change.

## 7. Things to know

- For a company that allows only one connection per login, or whose login needs a person's action, the form where QuantsDig goes and connects to a program that keeps running (attach; specification §2.1 and §10.1) suits better than the child-process form (stdio) QuantsDig starts. Build the reads first with stdio, and move when you need to.
- When you distribute market data by subscription, you must look at the subscriptions that were refused and ask again, and reconnect when the market goes silent (specification §7).
- The specification is 0.x (Draft). Until 1.0 the form can change, and a change is recorded in the change history at the end of the specification.
- A provider is an ordinary program that runs on your machine with your authority. **QuantsDig does not restrict where a provider communicates.** Read the contents of a provider you got from someone before you approve it. `hosts` of the declaration `provider.json` (the host names it communicates with) is shown on the approval screen, but it is the author's own statement and nothing enforces it. When you write one yourself, write every host it talks to in `hosts` (`[]` if it goes nowhere outside).
- When it does not connect well, look at `quantsdig provider doctor <name>` and the reason shown in the provider's detail on the screen (`VERSION_MISMATCH`, `SPEC_INVALID` and so on). The last few lines the provider wrote to standard error are shown too when it failed to start.

## 8. The copy at hand (provider-kit)

This document, the document for the AI, the specification, the template, and the mock and checking tools are also in the QuantsDig distribution. You can build one without being able to see the repository.

- Where: for the Windows app, `%LOCALAPPDATA%\Quants Dig Studio\dist\provider-kit\`. For every way of installing, it is in the version's folder of QuantsDig (`<home>/releases/<version>/provider-kit/`).
- The files are laid out as in the repository (`docs/provider-guide/AI.md`, `docs/spec/provider.md`, `examples/provider-template/`, `examples/provider-mock/`). The commands in this document run as they are if you type them in the `provider-kit` folder.
- `provider-kit.md` is the same contents in one file. For an AI that cannot read files (such as ChatGPT in a browser), attach this.
- An AI connected to QuantsDig by MCP can find this copy from the skill `provider-build`.
- When you replace the version, the copy is replaced too. Copy it to your own folder outside the copy before you start working.
