<!-- i18n: source=AI.md sha256=c912f8c09832 -->
# Document to hand to an AI: build a QuantsDig provider

English edition of [AI.md](AI.md). The Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when the Japanese changed after this text was written.

The user hands this document as it is to an AI (Claude Code, ChatGPT and others) so that it builds a provider for the user's own use. Read it as **work instructions to you, the AI**. The full specification is `docs/spec/provider.en.md` (English, the parts you need first) and `docs/spec/provider.md` (Japanese, the whole), the template is `examples/provider-template/provider.py`, and the checking tool is `examples/provider-mock/conformance.py`. All of them are in the `provider-kit` folder of the QuantsDig distribution (the place is in README.en.md §8). If you cannot read them, ask the user to attach `provider-kit.md` from the same folder.

## 0. What to ask the user first

**If the user only wants to supply a local file (such as a CSV) as a series**, replace questions 1–4 with these checks. Ask where the file is, what each column means, whether the publication time is known for each row, and whether the source permits storage. Also ask question 5 (the OS and language). No account or API is needed. Follow the precautions in section 1 and use `examples/provider-series/` at the start of section 5.

**For an external API**, confirm the following before writing code.

1. What it connects to (the company and the name of its API), and where that API's official documentation is. **Do not call, by guessing, an endpoint the documentation does not have.**
2. What the user wants: reads only, market data too, or orders as well. **Build only the reads first.** Add orders only after the user has confirmed the reads are right and only when the user asks for them clearly.
3. Whether there is a demo account or a paper account. If there is, connect to that first.
4. Whether the company's terms of use allow API use and a self-made program. The user reads and confirms this. You do not vouch that "it is fine".
5. The OS and the language to run on (if undecided, Python 3.9 or newer with the standard library only).

## 1. What you must not do

- **Never write a key, password, token or account number in code, a declaration, a log, an example or the conversation.** Do not have the user paste one. Declare a key as `kind: "secret"` in `params` of the declaration, and the user types it on the QuantsDig screen. The provider receives it in `hello.params.secrets`.
- Do not connect to a real account without the user's explicit approval. Run the check (`conformance.py`) with `--readonly` (it never sends `orders.place` or `orders.cancel`). The check without it sends orders, so **never** run it against a provider that is connected to a real account. A provider with order features added cannot be checked with `--readonly` (it fails); run the check without it only when connected to the company's demo account or to the mock.
- Do not send market values, balances or positions to logs or outside services. The provider may talk only to that company's API. Do not add usage reporting, auto-update or forwarding to another server.
- Write nothing but JSON messages to standard output (do not leave `print` debugging).
- Do not write in the declaration (`spec`) a feature you have not built.

## 2. The form of the exchange

QuantsDig starts the provider as a child process. Requests on standard input, answers on standard output. **One JSON per line (UTF-8)**, flushed as soon as written. End when standard input closes (EOF).

```
request  {"id": 7, "method": "account.balance", "params": {…}}
answer   {"id": 7, "result": {…}}
failure  {"id": 7, "error": {"code": "CONNECT", "message": "…", "retryable": true, "needs_human": false}}
```

- Answer each `id` once. An unknown method gets `METHOD_NOT_FOUND`. Ignore fields you do not know.
- Amounts, quantities and prices are **decimal strings** (`"1234.5"`). Never JSON numbers. Never turn a value computed in floating point into a string (use the company's answer string as it is, or a decimal type).
- Times are UTC RFC 3339 (`"2026-12-05T01:02:03Z"`). Dates are `YYYY-MM-DD`.
- An instrument is `{"market": "JP", "symbol": "7203"}`.
- **Leave out** a field you could not get. Do not fill it with `null`, `0` or an empty string. Write why you left it out in `unavailable` of the same row (`{"buying_power": "NOT_SUPPORTED"}`).
- Always write `retryable` and `needs_human` of a failure as booleans. QuantsDig decides what to do next by these two, not by `code`.

| Case | Examples of `code` | `retryable` | `needs_human` |
| --- | --- | --- | --- |
| Cannot connect, timed out, busy | `CONNECT`, `TIMEOUT`, `RATE_LIMITED`, `NOT_READY` | true | false |
| Refused by arguments or rules | `INVALID_PARAMS`, `ORDER_NOT_ALLOWED`, `READ_ONLY_STAGE`, `ACCOUNT_AMBIGUOUS` | false | false |
| A person's action is needed (log in again, etc.) | `AUTH_REQUIRED`, `TRADE_LOCK`, `TERMS_ACCEPT_REQUIRED` | false | true |
| An internal error | `INTERNAL` | false | false |

## 3. Methods a read-only provider answers

| Method | Answer |
| --- | --- |
| `hello` `{"protocol": {"min","max"}, "client": {…}, "stage": 0 to 4, "secrets"?: {name: value}}` | `{"protocol": "0.2", "provider": {"name","version"}, "epoch": "…", "instance"?: {"id","started_at"}, "now"?: "…"}`. Return the newest version both can speak. If they do not overlap, fail with `PROTOCOL_MISMATCH` and `detail: {"provider": {"min","max"}}` |
| `spec` `{}` | The declaration of abilities (4. below) |
| `ping` `{}` | `{"at": "…"}` |
| `shutdown` `{}` | Return `{}` and end |
| `accounts.list` `{}` | `{"accounts": [{"account": "…", "label"?: "…", "env": "REAL｜PAPER｜SIMULATED｜UNKNOWN", "currencies": ["JPY"], "base_currency": "JPY"}], "as_of": "…"}` |
| `account.balance` `{"account"?: "…"}` | `{"balances": [{"currency": "JPY", "cash": "…", "buying_power"?: "…", "net_liquidation"?: "…", "unavailable"?: {…}}], "as_of": "…", "method": "auto"}` |
| `account.positions` `{"account"?: "…"}` | `{"positions": [{"instrument": {"market","symbol"}, "quantity": "…", "avg_price"?: "…", "market_value"?: "…", "currency": "JPY"}], "as_of": "…"}` |
| `orders.list` `{"day"?, "client_id"?}` | `{"orders": […], "as_of": "…"}` (empty if you do not handle orders) |
| `fills.list` `{"cursor"?, "day"?}` | `{"fills": […], "next_cursor"?: "…"}` (same) |
| `orders.place`, `orders.cancel` | A read-only provider always fails with `READ_ONLY_STAGE` |

- `hello.provider.version` must be **exactly the same string** as `version` of the declaration file `provider.json`. If they differ, QuantsDig does not connect. `name` must match too.
- Answer `hello` at once, without waiting to connect to the company. Refuse requests made before the company is connected with `NOT_READY` (`retryable: true`).
- If `account` is omitted: the one account if there is only one, `ACCOUNT_AMBIGUOUS` if there are several.
- `env` is fact only. `REAL` for a live account, `PAPER` for a company's demo, `UNKNOWN` if you do not know.
- `as_of` is the time you received the values from the company.
- On a connection whose `hello.stage` is 0 or 1, even a provider that can place orders refuses `orders.place` and `orders.cancel` with `READ_ONLY_STAGE`.

## 4. The declaration

### The answer to `spec` (minimum)

```json
{"provider": {"name": "my-provider", "version": "0.1.0"},
 "protocol": {"min": "0.1", "max": "0.2"},
 "kind": "external",
 "execution": "API",
 "features": {"accounts.list": {}, "account.balance": {"fields": ["cash"], "source": "auto"},
              "account.positions": {"source": "auto"}, "orders.list": {}, "fills.list": {"cursor": "opaque"}},
 "markets": {},
 "rules": {"ruleset": "RATE"},
 "terms": {"compute_ok": "UNKNOWN", "storable": "UNKNOWN", "redistribute": "NO", "source": []}}
```

Without `provider.name`, `protocol`, `kind` (always `"external"` for an outside program), `execution` and `features`, QuantsDig does not connect and reports `SPEC_INVALID`. Write in `features` only the features you built.

### `provider.json` (the file you put in QuantsDig)

```json
{"name": "my-provider",
 "version": "0.1.0",
 "protocol": {"min": "0.1", "max": "0.2"},
 "command": {"windows": ["python", "C:\\…\\provider.py"], "unix": ["python3", "/…/provider.py"]},
 "params": [{"name": "api_key", "kind": "secret", "label": "API key"}],
 "needs": ["An API key with only the right to look up this company's account"],
 "hosts": ["api.example.com"]}
```

- `name` is 1 to 32 characters of lowercase ASCII letters, digits, `-` and `_`. The folder you put it in has the same name. **If the series is to be read by `import alt` of a Strategy, use `_`, not `-`** (the notation of `import alt` does not accept a `-` in `<name>.<dataset id>.v<schema_version>`; `series_rows` of QQL reads it).
- `command` has both the program to run (such as `python3`) and your own file as absolute paths. The child process gets only `PATH` and (on Windows) `SystemRoot`, and its working folder is not decided. Ask the user for the result of `which python3` (on Windows `where python`) on the user's machine and write that (an automatic start on a Mac does not have `/opt/homebrew/bin` in `PATH`; the `python` of Windows can be the Store's fake that only shows a notice). Never open a file by a relative path inside the program. No shell is involved (the array of arguments is started as it is). `{name}` in `command` is replaced by the value of `params` (a `secret` cannot be used for replacement).
- `kind` of `params`: `text`, `host`, `port`, `int`, `choice` (needs `choices`), `secret`. A field without `default` keeps the provider from starting until the user fills it in.
- No environment variable except `PATH` is passed. Name the ones you need, like `"env_pass": ["HOME"]`.
- `needs` is a sentence the person who approves reads. Write the rights it needs (look-up only, for example) as fact.
- `hosts` is all the host names this program talks to (`["api.example.com"]`; lowercase host names only, no URL, port, path or `*`; at most 16). `[]` if it goes nowhere outside. It is shown on the approval screen as it is. QuantsDig does not restrict communication, so your code is what keeps it from talking to anyone else.
- Where to put it: for the distributed build (the Windows app), `%LOCALAPPDATA%\io.github.quantsdig.studio\home\data\providers\<name>\provider.json` (if it was installed in the days of a previous name, the `home\data\providers\<name>\provider.json` of the folder in `%LOCALAPPDATA%` whose name begins with `io.github.` and ends with `.quantsdig` or `.qrp`; ask the user which it is). For QuantsDig run from the command line, `~/.qrp-rs/data/providers/<name>/provider.json` (on Windows `%USERPROFILE%\.qrp-rs\data\providers\<name>\`; if the user set the environment variable `QUANTSDIG_HOME`, there instead of `~/.qrp-rs`; the app does not read this variable). **The user places it and approves it on the screen.** You do not approve it in their place. Tell them that rewriting it makes it unapproved again.

## 5. The order of work

**If the user only wants to pass data (a series), start from `examples/provider-series/`, not from the template that reads accounts** (replace the `SOURCE` (10 lines) of `provider.py` with code that reads the user's data; for the check, run `pit_check.py` as well as `conformance.py --readonly` in 4. below). **If you know the time at which the source published a row, put it in `published_at` (a UTC RFC 3339 time); if you do not, do not guess one** (leave it out). Past data with no publication time is stored, but does not show up in a read at a given point in time. Tell the user this ([the guide](README.en.md) section 2, "Passing a file of your own"). The name of the sample is `my_series_provider`. When you copy it and give it the user's name (for example `my_daily`; no `-`), make these the same name: `name` in `provider.json`, `NAME` in `provider.py`, the folder name, the path in `command` of `provider.json`, and the name of the place the rows are taken into, `my_daily.<dataset id>.v1` (the same characters in `"relation"` of QQL and in `import alt my_daily.<dataset id>.v1 key <key> max_age none as f`) ([the guide](README.en.md) section 3). For a series alone, skip steps 1., 2. and 6. Test the conversion with made-up rows in step 3. The check in step 4. also sends the account calls, but the `provider-series` sample only returns a made-up account (`demo-0001`, balance 0, no positions) and does not read the user's account (as long as the account part of the sample is not changed, the notice "I will read the account" is not needed).

1. Start from `examples/provider-template/provider.py` (for another language, copy the same behavior).
2. Replace `read_accounts`, `read_balance` and `read_positions` with code that calls the company's API. Use only the calls in the official documentation, and keep the company's limits (the number of calls) inside the provider (QuantsDig does not know each company's limits).
3. Write a test that does not call the company's API. Put a sample of the company's answer (with made-up values) and check only the function that turns it into the shape of the answer.
4. Run the check.

   ```
   python3 examples/provider-mock/conformance.py --readonly -- <start command>
   ```

   Fix until it prints the pass line (the tool prints in Japanese by default: `適合: 落ちた検査なし`; with `--lang en` it prints `Conformance: no check failed`). If the provider supports account reads, this check actually reads the account, so **before you run it, tell the user "I will read the account. I will not send orders", and run it only after the user says yes.**
   If the user reads English, add `--lang en` to the checking tool (`conformance.py --lang en --readonly -- <start command>`; the sentences become English, and the order of the lines and the exit code are the same; the default is Japanese).
5. Write `provider.json`, and tell the user where to put it and how to approve it (4. of `docs/provider-guide/README.en.md`).
6. After it connects, have the user compare the balance and positions on the QuantsDig screen with the company's screen.

## 6. What to check yourself before you hand it over

- [ ] In the check (`--readonly`), none of the checks that were run failed (`Conformance: no check failed`). This is not "everything was verified": what a `PART` line (only the shape of the declaration was confirmed; the rows that were fetched were not checked), a `SKIP` line (not run) and the last line "But the checks on real data were not run" cover was not verified. You showed the output to the user as it is, and told the user what was not verified.
- [ ] The code, declaration, logs and tests have no key, no account number, and no real balance or market value.
- [ ] The only parties it talks to are the company's API, and you wrote all of their host names in `hosts`.
- [ ] No line writes anything but JSON to standard output. It ends on EOF of standard input.
- [ ] Even when an exception happens, it returns an `INTERNAL` failure, and does not log the text of the exception (a key or a value can be in it).
- [ ] `name`, `version` and `protocol` agree between `spec` and `provider.json`.
- [ ] You told the user, as it is, what you did not know and what you did not check (for example, how it behaves with several accounts).
- [ ] For a series, you did not guess a `published_at` for a row whose publication time you do not know. You told the user the number of rows with no publication time that `pit_check.py` prints at the end under "can it be used in past trials" ("no failure" does not mean that the rows can be read in a past trial).
- [ ] If you declared a series (`data.datasets`), you ran `pit_check.py` as well as `conformance.py --readonly` (which reads no rows, so does not see the mistakes of the answers; add `--env-pass` if an environment variable changes the behavior), and check 12 and C0 have no failure. These two fail only what QuantsDig does not use or refuses (`FIELD_TYPE_NOT_USED`, `ENTITY_NOT_USED`, `NAME_NOT_USED`, a value passed as a JSON number, a field that is not declared, and the like; see "When QuantsDig does not use a series, and when it refuses an answer" in the [guide](README.en.md)). Not failing is not proof that QuantsDig will take it in (a disagreement with a declaration taken in before, the confirmation of the terms of storage, and the real values cannot be seen by the kit). You also told the user that a `terms.storable` left at `UNKNOWN` is not taken in.

## 7. When you add market data or orders

Add them after the reads are done, and read the following sections of the specification. Do not build from the minimum form written here alone.

- For a company that allows only one connection per login, or whose login needs a person's action, guide the user to the form where QuantsDig goes and connects to a program that keeps running (attach; specification §2.1 and §10.1).
- The current price and subscription: specification §3.2, §4.4, §7. Look at the refused subscriptions (`denied`) and ask again. Reconnect to the company when the market goes silent. History: §3.3, §4.5. **If you distribute market data, read the clauses of the company's terms with the user and write them in `terms` (§9).**
- A series (data that belongs to no market; the `data.datasets` declaration and `data.read`): specification §3.4, §4.8, with the sample `examples/provider-series/` (read-only). Do not forget these three. (1) Write `access: "GRANTED"` in the declaration (without it, it is not used). (2) Returning `complete: true` at the first answer ends the past there (if you pass the source's history over several pages, keep `complete: false` until the last page). (3) `publication.availability` is `instant` if it is published at any time during the day with an exact time, and `next_day` if it is published in a batch for each day (when unsure, `next_day`). Do not put `published_at` on a row whose publication time you do not know (do not guess it). When you have built it, `examples/provider-series/pit_check.py` checks from the outside whether the rows have future information in them (Python standard library only; `--provider "<start command>"`; how to use it is in `examples/provider-series/README.en.md`). Passing the checker is not a proof that "there is no look-ahead".
- A series of daily bars (instrument code, day, four prices, volume, adjustment factor): the sample is `examples/provider-synth-bars/` (read-only; made-up instruments and made-up values; includes publication delays, corrections, a day with no prices and a day with only a volume). You build it the same way as the series above, and the conformance check is the same too (`examples/provider-mock/conformance.py --readonly`).
- A series of one exchange rate a day (currency pair, day, yen per dollar): the sample is `examples/provider-synth-usdjpy/` (read-only; made-up values; includes publication delays, corrections, a holiday on which the source says no value, and a value said again). A day on which the source says no value is handed over as a row with that field left out (empty `fields`), never filled with 0 or the previous value. You build it the same way as the series above, and the conformance check is the same too.
- Orders: §4.3, §4.6, §5. First decide which mechanism of the company the system that never places an order of the same `client_id` twice (idempotency) maps onto. If it cannot be mapped, declare `idempotency: "none"`, and keep the correspondence between `client_id` and the company's order number in a place that does not disappear. Do not quietly place again an order whose result you do not know. If the connection breaks after you handed an order to the company, answer with the order's `state: "UNKNOWN"`, not with the failure `CONNECT` (`CONNECT` only when it is certain that nothing was handed to the company). Even after a restart, make it able to rebuild the record from the company's order list (for orders in a group, from all the rows of the parent order). Write the orders the company deletes on expiry in `expires_at`. **You do not place a test order on a real account. The first order is placed by the user.** Before you build, read the shape of the check of `conformance.py --mock` with the mock (`examples/provider-mock/`).
