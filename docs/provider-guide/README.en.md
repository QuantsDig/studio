<!-- i18n: source=README.md sha256=9771658ece52 -->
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
- What the kit **cannot see**: a change that disagrees with the declaration taken in before (changing the order or the types of `fields`, or `entity.kind`, without raising `schema_version`; it is refused with `DECLARED_SCHEMA_CHANGED`, and what has been taken in is known only to the storage of QuantsDig); a Data Plane whose encryption setting does not fit (`SEALING_OFF`); the pace of intake (`rate_limit`); the real values of the source, and the person's confirmation of the terms of storage on the screen.
- The table of 20 deliberate mistakes (14 of the declaration, 6 of the answers), with what QuantsDig does and what the kit says of each, is in "When a mistake is made on purpose" of [examples/provider-mock/README.md](../../examples/provider-mock/README.md).

**Where the rows taken in go**: into a series of the declared name (`<provider name>.<dataset id>.v<schema_version>`), which you read with the `series_catalog` and `series_rows` of QQL, and from the expression of a Strategy with `import alt` (shut in the distributed builds). **They are not yet connected to the paths where a calculation reads prices (daily bars) or exchange rates (dollar-yen)**: passing a series of daily bars or dollar-yen does not replace the intake QuantsDig has built in.


## 3. Steps to build one (read)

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

1. Make the place for it. In the distributed build (the Windows app) it is `%LOCALAPPDATA%\io.github.quantsdig.studio\home\data\providers\<name>\` (if you installed it in the days of a previous name, the `home\data\providers\<name>\` of the folder in `%LOCALAPPDATA%` whose name begins with `io.github.` and ends with `.quantsdig` or `.qrp`). For QuantsDig run from the command line it is `~/.qrp-rs/data/providers/<name>/` (on Windows `%USERPROFILE%\.qrp-rs\data\providers\<name>\`; if you set the environment variable `QUANTSDIG_HOME`, there instead of `~/.qrp-rs`; the app does not read this variable). The folder name is the same as `name` in `provider.json`. `name` is 1 to 32 characters of lowercase ASCII letters, digits, `-` and `_`.
2. Put `provider.json` and your program there. In `command` of `provider.json`, write both the program to run (such as `python3`) and your own file as **absolute paths**. The child process QuantsDig starts gets only `PATH` and (on Windows) `SystemRoot`, and its working folder is not decided. The `PATH` of a QuantsDig started automatically at login can be shorter than your terminal's (a Python installed with Homebrew on a Mac is in `/opt/homebrew/bin`, which is not in it; on Windows `python` can hit the Store's fake that only shows a notice). Inside your program too, never open a file by a relative path. `version` must be exactly the same string as the one your program answers at `hello` (if they differ, it does not connect). `name` must match too.
3. Open "Data settings" → "View providers" on the QuantsDig screen. If you put the files there after starting QuantsDig, press "Reload". The list also shows the bundled providers (such as gmo-fx) as "unapproved" until they are approved. Choose yours, read the start command and the fingerprint, and **approve**. The approval is for the bytes of that `provider.json`. If you rewrite it later it goes back to unapproved.
4. Fill in the fields for the destination or the key, if there are any, and save. After the approval a "Check connection" button appears; press it and read the result (whether `hello` passed and whether `spec` could be read). "Check status" is a different display: a list of the facts of the present state. From the command line: `quantsdig provider status <name>` and `quantsdig provider doctor <name>`. The detail shows "Checked on a real account: no (paper only)". This means QuantsDig has no record of having checked that provider on a real account, and today it shows so for every provider. Which account your provider is connected to shows in `env` of the account list.
5. On the "Accounts" screen, register the provider's account as a QuantsDig account. Before the registration you pass the "confirm before reading" window twice (before reading the account list, and before reading a sample of the balance). The stage at registration is fixed at 1 (read); you change it after the registration. With the template as it is, the account appears as "the template's account" marked [simulated] (because `env` is `SIMULATED`). When you connect your own account, set `env` to the fact (`REAL` for a live account, `PAPER` for a company's demo). The template returns cash only, not buying power or net liquidation value (add them in `read_balance` if you return them).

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
