<!-- i18n: source=provider.md sha256=50cb8ce36a2a -->
# Provider Spec (the specification of account and market-data providers)

English edition of [provider.md](provider.md). The Japanese text is the original and the whole; if the two differ, the Japanese is right. `node scripts/i18n-sync.mjs check` reports when the Japanese changed after this text was written.

**What is translated here (2026-12-27, first edition):** §0 to §5 (declaration, methods, history, the series `data.read`, failures), §8 to §10 (what QuantsDig promises, terms, placement and start) and §12 (the conformance check). These are the sections you need to **add a new data source to QuantsDig and run the conformance check**. **Not yet translated** (read the Japanese): §4.6 and §4.7 (opening and closing positions, resting orders, `orders.amend`), §6 (states as QuantsDig shows them), §7 (notifications and recovery), §11 (implementation state), §13 (change history). Where this text points to one of them, it says so.

Version: **0.4 (Draft)** (the version of the rules this document writes down. `datasets` of history and `market.history` are 0.2; `position_effect` and `orders.amend` are 0.3; the series `data.datasets` and `data.read` are 0.4. The history is in §0.1 and §13). **The range of versions exchanged at `hello` stays 0.1 to 0.2**; the features of 0.3 and 0.4 are read from the declaration in `spec` (`features`, `data`), not from the version at `hello` (§0). The goal is that a third party can build, from this document alone, a **provider** that connects to a broker or a market-data vendor. The reference implementation is `mock` (a deterministic mock provider; §12).

The entrance to building one is [docs/provider-guide/README.en.md](../provider-guide/README.en.md) (steps for a person); the document to hand to an AI that builds it is [docs/provider-guide/AI.en.md](../provider-guide/AI.en.md); the read-only template is [examples/provider-template/](../../examples/provider-template/README.en.md) (2026-12-05). This document holds all the rules and the dates they were decided.

The labels are the same as in the [README](README.md) (no mark = a settled behavior, **default**, **open**). In addition this document uses **[Proposal]** = written as a proposal, which can change until it is checked on a real machine, and **[Reserved]** = only the name is decided, not the form.

> **When you read this inside the kit (`provider-kit/` of a distributed build)**: the paths under `crates/` and `scripts/`, `examples/provider-synth-fx`, and the targets of the links in the text such as `data.md`, `live.md`, `qql.md` and `runtime.md`, and the other documents besides this one, the guide, the template, the series sample and the mock, are **in the source of QuantsDig itself (the repository)**. The kit does not carry them, so you cannot open them from the kit alone.

## 0. Position and versions

- A provider is a **resident process** that runs outside QRP, and the QRP Service holds one connection to each. It has two ways of living: **spawn** = QRP starts it as a child process, and **attach** = QRP goes and connects to a provider that is already running (the main path for always-on connections; replacing QRP does not cut the subscriptions, the windows or the gateway logins). Exchanging balances, positions, orders and fills (the account side), and, in the future, getting market data (the market side), use **the same messages**. QRP never branches by the name of a company; it looks only at the fields of the provider's declaration (`spec`, §3).
- **The version is `MAJOR.MINOR`** (no PATCH). A correction of a mistake or of wording in the specification does not raise the version and is recorded in the change history at the end (§13). It is counted apart from QRP's release version (`vYYYY.MM.DD.N`), and the release notes say "supports Provider Spec x.y".
  - **MINOR**: only **adds** optional fields, feature names, reason codes and order kinds. A receiver **ignores** fields it does not know and names that begin with `x-`.
  - **MAJOR**: changes or removes the meaning of an existing field, a required field, a message name, or the rules of idempotency and of the enforcement of stages.
  - **While it is 0.x, even a MINOR may break** (because it has not been checked on a real account). **1.0 is the version in which the reads on a real account and a small order have been confirmed and the conformance check (§12) passes.**
- The exchange is `hello` (§2.2). The provider gives the range of versions it can speak, and QRP gives its own (from 0.2: the overlap with `protocol` of the placed declaration `provider.json`; a provider that can speak a newer version than its declaration speaks within the range of the approved declaration), and the **largest MINOR common within the same MAJOR** is used. If they do not overlap, that provider becomes `ATTENTION` (reason `PROTOCOL_MISMATCH`, with both ranges) and its features are not enabled.
- The rule sets (the rules of fees and holds: [costs.md](costs.md), [trading.md](trading.md#44-brokerの規則provider)) are QRP's data and **do not belong to the provider** (because a Backtest with no connection uses them). The provider only names the ID in `rules.ruleset`. The version of the rule set (`ID@version`), the version of the provider (`provider.version`) and the version of this specification are **separate axes**; do not mix them.
- The number of a version is used in three places. **Do not mix them**: (1) the version of this document (the first line; the number in the order the rules were added; 0.4), (2) the version exchanged at `hello` (above; what QRP can speak now is 0.1 to 0.2; `SUPPORTED`), (3) the range the conformance runner checks (§12; the "0.1" in the title of `conformance.py` is a remnant of the version it was first written for, and the check includes the items of 0.2 and 0.4). Even if (1) is ahead of (2), the added features are optional, so an old provider keeps working without raising the version spoken at (2).
- Do not put judgment labels or the words "safe" and "recommended" in a declaration or a response. A declaration writes only facts.
- The data layer (the side that writes to the Data Plane): in 0.2 a path was added by which QRP takes a provider's history (`market.history`) into the Data Plane (§3.3, §4.5). **QRP takes in only what it can tell it can use from the declared facts**, and today that is the 1-minute BID and ASK bars (`fx_bar_m1`). The daily bars and the financial statements of Japanese equities stay with the built-in source (J-Quants), and a provider's daily bars are not taken in (decision 2026-11-23).

### 0.1 What is promised about versions (what is stable and what is provisional)

The state of each part of this document now. It is **a table that lines up the promises that already exist in one place** and adds no new promise (the basis is in the section of the right column). The labels are as above (no mark = a settled behavior, **default**, **open**, [Reserved], [Proposal]).

| Part | State | Basis |
|---|---|---|
| The transport (one JSON per line on standard input and output), the form of a message, `hello` and `spec`, the form of an error, idempotency, the enforcement of stages | A settled behavior (since 0.1) | §2, §5 |
| The account side (`accounts.list`, `account.balance`, `account.positions`, `orders.*`, `fills.list`) and the declaration of abilities (`features`, `markets`) | A settled behavior (since 0.1) | §3.1, §3.2, §4.2, §4.3 |
| Opening and closing positions, resting orders (`position_effect`, `close.positions`, resting orders) and `orders.amend` | **Default** (added as optional in 0.3) | §4.6, §4.7, §13 |
| History `market.history` and `datasets` | A settled behavior (since 0.2) | §3.3, §4.5 |
| Series `data.datasets` and `data.read` | **Default** (0.4, 2026-12-12). The range of versions spoken at `hello` stays 0.1 to 0.2, and `spec.data` is read whatever the version number | §3.4, §4.8, §11, §13 |
| Account rules `account_rules` | Optional. You need not write it | §3.5 |
| The frame of notifications (`session`, `attention`, `spec.changed`, `account`, `orders`, `fills`; `epoch`, `seq`, detecting gaps) | A settled behavior (since 0.1) | §7 |
| **Market notifications and current values** (the forms of `market.quote`, `market.ticks`, `market.snapshot`) | **A provisional form.** It only writes down the form QRP reads now, and **is not yet a promise of a version**. The form can change | §4.4, §7 |
| `market.depth`, `market.bars.minute` | Only the names are [Reserved]. The form is not decided | §3.2, §7 |
| The terms declaration `terms` | A settled behavior (the vendor's terms are declared as facts; QRP does not check the declaration) | §9 |
| Placement and start (`install`, `launch`, how to place the declaration file, approval) | **Default** (only the rule that carries the approval of a bundled provider over to a new version is **decided**, 2026-12-01) | §10, §10.1 |
| The WebSocket and HTTP transports | Not defined [Reserved] | §2.1 |

- **While it is 0.x, even a MINOR may break** (the rule above in §0; because it has not been checked on a real account). The specification, the runner of the conformance check and `mock` are handed out **together in the same version** (the check is §12; what is handed out is `provider-kit/` in §10).
- For those who build a provider that uses a "provisional form": a receiver ignores fields it does not know and names that begin with `x-`, so it is safe on the side that adds (the `x-` fields). Do not depend too much on the form itself (the names, types, units, order of the fields and how duplicates are treated).
- [Proposal] A proposed condition for putting a provisional form into a promise of a version: the version in which the rules of form, unit, order and duplicates have been checked on a real account and fixed (whether to match it to the condition of `1.0`, "the reads on a real account and a small order confirmed, the conformance check passing", or to decide only the market notifications first, is **open**). Until it is decided it stays a provisional form as in the table above.

### 0.2 How versions are counted (six axes, **default**, 2026-12-29)

Versions are split into six axes, and their names and the rule for raising each are fixed in the first version. **Do not mix the axes** (this follows "the version number is used in three places" above 0.1; it re-arranges existing promises and changes no behaviour).

| Axis | Version of what | Where it is written | Raised when |
|---|---|---|---|
| ① Wire protocol | The version exchanged in `hello` (`MAJOR.MINOR`) | §0, §2.2 | The rule of §0 (MINOR = only adds, MAJOR = changes a meaning, a required field or a name) |
| ② Connection | The provider's version (`version` of the declaration `provider.json`, `provider.version` of `spec`) | §3, §10 | When the declaration or behaviour changes. A changed declaration is approved again (§10) |
| ③ Meaning of data | The dataset's `schema_version` (the `v<N>` in a Data Plane relation name) | §3.4, data.md 4.23 | When a meaning, type or unit changes. It becomes another relation and the old rows stay. Only adding a column (`extends`) does not raise it |
| ④ Direct-read shape | The version of the promise on layout, unit, missing values and pinned generations that an outside reader interprets | data.md 4.28 | It has no number while no promise is published |
| ⑤ Internal storage | The Data Plane manifest `format` | data.md chapter 3 | When the host adds a column. Counted apart from ② and ③ |
| ⑥ Released version | The release version (`vYYYY.MM.DD.N`) and the `BUILD_ID` of what is handed out (the identity of an update) | The release notes | When handed out. The release notes say "supports Provider Spec x.y" (§0) |

- **Rule of compatibility**: it is compatible (only adds) only when the older side can **safely ignore** a field it does not know. Shrinking or reordering a field, or changing a meaning, type or unit, is not compatible and raises a version (① MAJOR, ③ another relation). A feature that must not be ignored (one whose silent absence changes a value or safety) should **make the start refuse before it begins**; the name of the mark for it is reserved in §3.6 (it does nothing now).
- **What QRP does now** (fact): a receiver ignores fields of `spec` it does not know and names that begin with `x-` (§0). The declaration file `provider.json` refuses fields it does not know (the fields `hosts` and `synthetic` are accepted only by the QRP that added them).

## 1. Terms

| Term | Meaning |
| --- | --- |
| Provider | A child process that speaks this specification. The link to a company's API or gateway (OpenD, IB Gateway/TWS and so on) |
| Gateway | A resident application, already logged in, that a company hands out. The login (PIN, two-factor) is held here |
| Consumer | The part inside QRP that uses a provider's accounts and market data (the ledger, the screen, the reports) |
| Stage | "How far it may write", which QRP holds for each account (0 code only / 1 read / 2 small amounts with manual approval / 3 order after confirming a draft / 4 automatic). Raising a stage always needs the user's explicit approval |

## 2. Transport and messages

### 2.1 Transport

Over every transport a message (§2.2) is **one JSON per line** (UTF-8, newline-delimited, at most 1 MiB per line), and its contents do not depend on the transport. Do not leave the character encoding of standard input and output to the machine's default; the provider sets UTF-8 itself (Python opens standard input and output that are not a terminal in the machine's default encoding; on a Japanese Windows that is cp932, lines with Japanese in them cannot be read and the connection fails. The two programs in `examples/` set it at the very start with `utf8_stdio()`).

| Transport | Lifetime | When to use |
| --- | --- | --- |
| **stdio** | spawn | QRP starts a child process, and QRP→provider goes to standard input and provider→QRP to standard output. Standard error is only for logs a person reads and **must not carry secrets or market values**. Write nothing but messages to standard output. For the mock, the conformance check, development and read-only daily batches |
| **UDS** (Unix domain socket) | attach | The same PC. Only the owner can read and write the socket file (0600). QRP connects to it. Not available on Windows |
| **TCP+TLS** | attach | Another PC (such as the link to the Windows-only kabu Station). QRP connects to it. The sha256 fingerprint of the server certificate is fixed in QRP's settings (pinning), and the authentication goes in `hello.params.auth.token`. [Not implemented on the QRP side] |

- WebSocket and HTTP are not defined [Reserved]. Standard input and output over ssh is not adopted (because the provider's lifetime would be tied to QRP; you can use it by writing it in `command` of `launch: spawn`, but it does not suit an always-on connection).
- **A spawned child process ends by itself when standard input reaches EOF** (so that no orphan is left when QRP goes down). Required. **An attach provider does not end when the connection is cut** (`shutdown` means "close this session", and the provider does not end).
- A spawn starts with an empty environment and passes only what is needed (what searching `PATH` and the like needs, and the `env_pass` the declaration file names). QRP's keys for J-Quants and the AI are not passed to the provider. QRP passes no secret to the provider.
- **There is one session at a time per provider.** A second connection is refused at `hello` with `SESSION_BUSY` (`retryable: true`). If there is no traffic for `limits.session_idle_s`, the provider may close the session by itself (QRP keeps it with `ping`).

### 2.2 The form of a message (JSON-RPC style)

```
request   {"id": 7, "method": "orders.place", "params": {…}}
response  {"id": 7, "result": {…}}
failure   {"id": 7, "error": {"code": "BROKER_REJECTED", "message": "…", "retryable": false, "needs_human": false, "detail": {…}}}
notice    {"event": "orders", "epoch": "e3", "seq": 12, "at": "2026-11-19T01:02:03Z", "data": {…}}
```

- `id`: an integer QRP gives (unique within a connection). The provider responds to the same `id` once. The order of responses need not be the order of the requests.
- Requests go QRP→provider. Notices (`event`) go provider→QRP. **The provider never sends a request to QRP.**
- Times are UTC RFC 3339 (`Z`). Dates are `YYYY-MM-DD` (Tokyo's calendar; the market's own calendar if the market is different).
- **Amounts, quantities and prices are decimal strings** (`"1234567.5"`). Do not put them in JSON numbers (to avoid rounding). A number of shares is a string of an integer. Currencies are ISO 4217 (`"JPY"`).
- An instrument is `{"market": "JP", "symbol": "9831"}`. `market` is `JP`, `US` and so on. QRP holds the correspondence with its internal instrument ID (`JP_9831`).
- An unknown method gets `error.code = "METHOD_NOT_FOUND"`. Ignore fields you do not know.

### 2.3 `hello` and `spec`

```
→ {"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.2"},
     "client": {"name": "qrp", "version": "vYYYY.MM.DD.N"}, "stage": 1}}
← {"id": 1, "result": {"protocol": "0.1", "provider": {"name": "mock", "version": "0.1.0"}, "epoch": "e1",
     "instance": {"id": "i-7f3a", "started_at": "2026-11-20T00:00:00Z"}, "now": "2026-11-20T01:02:03Z"}}
→ {"id": 2, "method": "spec", "params": {}}
← {"id": 2, "result": { …the declaration (§3)… }}
```

- **Secret values** (2026-11-26): if the `params` of the declaration has a `kind: "secret"` and its value is set, QRP puts it in `hello.params.secrets` (`{name: value}`). Only those that are set are put there, and if the declaration has none the field is not sent at all. A secret does not appear anywhere but `hello` (not in `command`, the environment, logs or the display of states).
- `hello` is sent once at the start of every connection. `stage` is the highest stage QRP allows on this connection (0 to 4). **A provider does not declare a feature beyond what its credentials allow.** QRP does not call a write above `stage`.
- If the versions do not agree: `error.code = "PROTOCOL_MISMATCH"` with `detail: {"provider": {"min", "max"}}`.
- **`hello.provider.version` must be the same string as `version` of the placed declaration `provider.json`** (2026-11-24). If it differs, QRP does not connect, and makes it `ATTENTION` (reason `VERSION_MISMATCH`, `needs_human`). The message shows both versions. It does not retry until the settings or the approval change, or until it is started again with `start`. Reason: the approval is for the declaration file, and if a resident process of the previous version is left after the version was replaced, it would connect to a version that has not been approved (in production it reconnected to the resident process of the version before the replacement).
- `epoch` is an identifier of **the range in which it can be guaranteed that the `seq` of notices is continuous**, and it is new for each session. Even in the middle of a session, when the provider remakes what it is watching (for example reconnecting to the gateway), it issues a new `epoch` and counts the later notices again under that `epoch`. The receiver takes a change of `epoch` as a sign to take the state again by queries (§7).
- `instance` identifies **the provider's process** (`id` is new for each process, `started_at` is the time it started). It is a fact by which, with attach, you can tell whether the provider kept running while QRP was replaced. `now` is the provider's clock (QRP shows the difference as `clock_skew`). Both are optional, but an attach provider returns them.
- `spec` may be called any number of times. When the declaration changes, a `spec.changed` notice is issued (§7).

## 3. The declaration of abilities (`spec`)

```
{ "provider": {"name": "…", "version": "…"},
  "protocol": {"min": "0.1", "max": "0.1"},
  "kind": "manual | virtual | external",
  "execution": "HUMAN | SIMULATED | API",
  "connection": {"always_on": true,
                 "planned_cuts": [{"name": "daily_restart", "at": "03:30", "tz": "Asia/Tokyo", "duration_min": 10}],
                 "reauth": {"every": "weekly", "human": true}},
  "limits": {"subscribe_lines": 100, "rate_limit": "10/s", "open_orders": 5, "session_idle_s": 60, "events_per_s": 50},
  "features": { … §3.1 … },
  "markets": { … §3.2 … },
  "rules": {"ruleset": "RATE"},
  "account_rules": { … §3.5 … },
  "terms": { … §9 … } }
```

- `kind`: `external` = connects to a company's API, `virtual` = a virtual account whose fills QRP's engine makes from the daily bars, `manual` = a person trades on the company's screen and reports it to QRP. `virtual` and `manual` are **built into QRP** (they are not outside processes; the fills of a virtual account must be bit-identical with the Backtest). The only `kind` of an outside process is `external`.
- `execution`: who executes orders (`HUMAN`, `SIMULATED`, `API`).
- `connection.planned_cuts`: **planned breaks** (a daily restart, a closed hour, a regular logout). QRP shows a disconnection inside one as `planned` (a display of fact).
- `connection.reauth`: the period at which the company's circumstances make you log in again (`every`: `daily`/`weekly`/…), and whether a person's action is needed (`human`). QRP shows the period as a fact, and when a person's action is needed it waits for `attention`.
- `limits`: the subscription room (instruments, lines), the call limit (`rate_limit`), the number of unfilled orders that can be out at once (`open_orders`), the seconds of silence after which the session is closed (`session_idle_s`), and the upper limit of notices pushed out per second (`events_per_s`). QRP keeps the same limits.

### 3.1 `features` (the account side)

Do not write a feature you do not have (QRP hides it or disables it with a reason; it never quietly substitutes).

```
"features": {
  "accounts.list":     {},
  "account.balance":   {"fields": ["cash", "buying_power", "net_liquidation"], "source": "auto | declared"},
  "account.positions": {"source": "auto"},
  "orders.list": {}, "fills.list": {"cursor": "opaque"}, "orders.cancel": {},
  "orders.place": {
    "order_types": [{"kind": "MARKET", "session": "OPEN", "valid": ["DAY"], "venue": "BROKER | EXCHANGE", "rules": "RATE"}],
    "amend": false,
    "idempotency": "client_id | sequence | remark | order_ref | none",
    "min_unit": 100, "odd_lot": false, "partial_fills": true,
    "cutoffs": {"MARKET_OPEN": {"time": "08:55", "tz": "Asia/Tokyo", "kind": "BROKER_DEADLINE | ADVISORY"}} },
  "events": {"topics": ["session", "orders", "fills", "account"]} }
```

- `order_types` is an **open list of combinations of kind × time of day × validity**. What QRP **implements and uses to place orders** is only `MARKET` × `OPEN` (a market order at the open). Other kinds are used after the rule for reproducing them in the backtest has been decided. QRP does not send them even if they are declared.
- `order_types[].venue`: where that order is executed (`BROKER` = held by the company [stop orders and the like], `EXCHANGE` = sent to the exchange). `rules`: the ID of the rule set of fees and holds for that kind (some companies differ by the kind of order; `rules.ruleset` in §0 is the default for the whole account, and this overrides it).
- `idempotency`: which mechanism of the company the system by which resending the same `client_id` does not place twice was mapped onto. A company where it cannot be mapped writes `none`, and QRP does not resend but checks with `orders.list` (§5.3). **A provider with `none` makes the table of the correspondence between `client_id` and the company's order number persistent** (so that it can look up `client_id` in `orders.list` even if the process restarts).
- `cutoffs.kind`: `BROKER_DEADLINE` = the company's deadline (not sent after it), `ADVISORY` = a guide.
- `source: declared` is a value that cannot be taken from the company by machine and that a person reports (`manual`).

### 3.2 `markets` (features by market, including the market-data side)

Features that depend on the market are put in `markets.<JP|US|…>`.

```
"markets": {"JP": {
  "universe":         {"access": "GRANTED", "fields": ["lot_size", "listed_on", "delisted_flag"], "includes_delisted": "UNKNOWN"},
  "market.snapshot":  {"access": "DENIED", "reason": "NO_QUOTE_RIGHT", "fixable_by_user": "UNKNOWN"},
  "market.history":   {"access": "GRANTED",
      "granularity": {"DAY": {"depth_days": 7300, "max_bars_per_call": 5000}, "MIN1": {"depth_days": 7, "max_bars_per_call": 1000}},
      "adjust": ["NONE", "FORWARD"], "includes_delisted": "NO",
      "quota": {"unit": "instrument_per_window", "window_days": 7, "limit": 100}, "rate_limit": "10/30s",
      "terms": { … §9 … }},
  "market.subscribe": {"access": "GRANTED",
      "kinds": {"quote": {"access": "GRANTED", "throttle_ms": 400}, "bars.minute": {"access": "UNTESTED"},
                "depth": {"access": "GRANTED", "levels": 10}, "ticks": {"access": "DENIED", "reason": "NOT_SUPPORTED"}},
      "consumes": ["subscribe_lines"], "quotas": {"subscribe_lines": 50}},
  "orders.place":     {"access": "UNTESTED", "order_types": [ … ], "min_unit": 100, "odd_lot": false} }}
```

- `access`: `GRANTED` / `DENIED` (with `reason`) / `UNTESTED` (only declared, not yet checked on a real machine). **Never quietly show "usable".** QRP does not count `UNTESTED`, `DENIED` and `UNKNOWN` as a satisfied condition (the write side especially).
- `reason` is an open list (for example `NO_QUOTE_RIGHT`, `NOT_SUPPORTED`, `NOT_LOGGED_IN`). `fixable_by_user` is a **fact** about whether a purchase or logging in again fixes it (`YES`/`NO`/`UNKNOWN`). Never write "it will be fixed".
- Shared rooms (subscription lines, the history room) are expressed with `consumes` (the names of the rooms used) and `quotas` (the size of the rooms).
- The **form of the market data**: the form of a bar of history (`bar`) was decided in 0.2 (§3.3, §4.5). The forms of the current value, the order book and subscribed bars are not decided [Reserved]. The declarations of `market.snapshot`, `market.history` and `market.subscribe` (who has what) are valid since 0.1, and what the methods contain is in §4.4.

### 3.3 What can be taken as history (`datasets` of `market.history`, 0.2)

Decision (2026-11-23): providers are written by users, so **the specification does not hard-code the companies it had in mind**. A provider declares what it can take and what it cannot as facts, and QRP, from those facts, uses what can be used to the full and shows what cannot be used with a reason.

```
"market.history": {"access": "GRANTED", "rate_limit": "1/s", "terms": { …§9… },
  "datasets": [
    {"id": "fx.m1", "shape": "bar", "class": "FX", "symbols": ["USD_JPY"],
     "granularity": {"MIN1": {"from": "2023-10-28", "max_span_s": 86400}},
     "sides": ["BID", "ASK"], "fields": [],
     "access": "GRANTED", "rate_limit": "1/s", "terms": { … } } ] }
```

| Field | Meaning | If you do not write it |
| --- | --- | --- |
| `id` | A name the provider gives and never changes. It is passed as `dataset` of `market.history` | Not counted as a dataset |
| `shape` | The form of a row. All 0.2 decides is `bar`. Others are names that begin with `x-` | Not counted as a dataset |
| `class` | What the values are (`FX`, `EQUITY`, `INDEX`, `CRYPTO`…; an open list). Only `CRYPTO` is used, to decide where bars of trades are taken in (below). The rest is for displaying the fact | Not shown |
| `symbols` | The list of symbols that can be taken. A currency pair of FX is `base_quote` (ISO 4217; `USD_JPY`) | No list (you ask for a symbol by name) |
| `granularity.<bar>` | The bars that can be taken (`MIN1`, `DAY`…). `from` = the first day or time that can be taken (UTC), `max_span_s` = the longest width one request may ask for (seconds) | No `from` = the first is not known; no `max_span_s` = the number of requests is not known |
| `sides` | The sides a row has. `TRADE` (trades), `BID`, `ASK` | No sides (cannot be used for a `bar`) |
| `fields` | Values besides the four prices (`volume`, `turnover`…) | None |
| `access`, `rate_limit`, `terms` | Values for each dataset. If absent, the value of `market.history`; `terms` falls further back to `spec.terms` (the same order of overriding as §9) | No `access` is not counted as permission. No `rate_limit` means QRP calls once a second |

- **QRP does not fill in what is not written** (the number of requests and the time needed are shown as "unknown", and whether it may be stored is not counted as permission).
- **What QRP uses now** (decided from facts; not by company name or dataset name): `shape` is `bar`, `granularity` has `MIN1`, `sides` has both `BID` and `ASK`, `access` is `GRANTED`, and the symbol is in QRP's table of currency pairs (`qrp_data::FX_PAIRS`) → taken into [`fx_bar_m1`](data.md#413-fxの1分足fx_bar_m1). Extra sides, bars and values do no harm (they are only not used).
- **Bars of trades** (2026-12-10, the user's permission): `shape` is `bar`, `granularity` has `MIN1`, `class` is `CRYPTO`, `sides` has `TRADE`, `fields` has `volume`, `access` is `GRANTED`, and the symbol is in QRP's table of crypto symbols (`qrp_data::CRYPTO_SYMBOLS`) → taken into [`crypto_bar_m1`](data.md#422-暗号資産の1分足crypto_bar_m12026-12-10). A dataset that has both `BID` and `ASK` stays on the `fx_bar_m1` path above whatever its `class` is (the earlier decision is not changed).
- **What is not used is shown with a reason** (`not_used.code` and a sentence of fact): `SHAPE_NOT_USED`; `GRANULARITY_NOT_USED` (no 1-minute bars declared; daily only, for example); `SIDES_NOT_USED` (only one of BID and ASK; or bars of trades only, where `class` is not `CRYPTO` or the volume `volume` is not declared); `ACCESS_NOT_GRANTED`; and for each symbol `SYMBOL_NOT_DECLARED` and `SYMBOL_NOT_HELD` (not in the table of symbols of the target relation). Adding a form that is used is a version raise of QRP, and then the same declaration becomes usable as it is.
- **Conditions of storing** (the matching of §9, made effective for this feature): if `terms.storable` is `YES` it is taken in. If it is `CONDITIONAL`, it is taken in only when there is a record that the user checked the conditions (when, and which conditions; `history` in `providers/<name>/state.json`), and it is checked again when the sentence of the conditions changes. `NO`, `UNKNOWN` and no declaration are not taken in (`TERMS_NOT_STORABLE`).
- **The line drawn** (decision 2026-11-23): only the **finalized bars** taken by `market.history` become input to a backtest. QRP storing bars that arrive by subscription (`market.subscribe`) (real-time accumulation) is handled in another place and another stage, and is not mixed into the place of history [Reserved]. Data of a provider with no history cannot be used for a backtest until the stage of accumulation exists.

### 3.4 Data that belongs to no market (`data.datasets`, 0.4)

Decision (2026-12-12): let users add any data (alternative data) from a provider. Some of it belongs to no market, unlike bars and accounts, so it is declared in `spec.data`, outside `markets`. QRP builds the columns from the declared facts and holds them as a relation of the Data Plane ([data.md](data.md) 4.23).

State of the implementation (2026-12-12; the last sentence below was corrected on 2026-12-26): the part that reads the declaration (`data` of `crates/qrp-provider`) and the part that decides the target from the declaration and puts `data.read` into the Data Plane (`provider_data` of `crates/qrp-cli`; the operation is §4.8) are **implemented**. The daily round of intake (only the datasets a person wrote in the file `provider-data-follow` directly under the home; [data.md](data.md) 4.23), the entrance that reads from queries (`series_catalog` and `series_rows` of QQL) and the entrance that reads from expressions (`import alt`; in a distributed build it is shut for a while; [dsl.md](dsl.md) §3) were **implemented** on 2026-12-26. The entrance to turn it on from the screen is not implemented. "Display only for now" in the table below means a field that is read as part of the declaration and shown in the list, but is not yet used by the behavior.

```
"data": {"datasets": [
  {"id": "retail.footfall.d1", "shape": "series", "schema_version": 1,
   "title": "…", "description": "…",
   "entity": {"kind": "instrument", "class": "EQUITY", "scheme": "JP_CODE"},
   "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
   "fields": [{"name": "visits", "type": "decimal", "unit": "count", "description": "…"}],
   "publication": {"stamped": true, "lag": null, "availability": "next_day"},
   "storage": {"sealed": true}, "schedule": {"daily": true},
   "history_from": "2019-01-01",
   "access": "GRANTED", "rate_limit": "1/s", "terms": { …§9… } } ]}
```

| Field | Meaning | If you do not write it |
| --- | --- | --- |
| `id` | A name the provider gives and never changes. Lowercase letters, digits, `.` and `_`. It is passed as `dataset` of `data.read` | Not counted as a dataset |
| `shape` | The form of a row. All 0.4 decides is `series` (rows of observations; §4.8). Others are names that begin with `x-` | Not counted as a dataset |
| `schema_version` | The version of the form (an integer of 1 or more). If you only add to `fields`, it is the same version. If you change a meaning, a type or a unit, raise it (QRP holds it as a separate relation, and the rows of the earlier version stay) | 1 |
| `title`, `description` | A name and an explanation a person reads (facts only) | Not shown |
| `entity.kind` | What a row is tied to. `instrument` (an instrument; `scheme` is the numbering system, `class` is as in §3.3), `fx_pair` (`base_quote`), `currency` (ISO 4217), `market` (one value for the whole; the `entity` of a row is `*`), `custom` (a free key the provider decides). An open list | Not used (`ENTITY_NOT_USED`) |
| `period.kind` | Whether the `period` of a row is a date (`date`) or a time (`time`; UTC, RFC 3339) | Not used (`PERIOD_NOT_USED`) |
| `period.zone` | For a series of dates, which region's day that date is (an IANA name). Display only for now | UTC |
| `period.frequency` | The interval of the values. A width of ISO 8601 (`PT1S` to `P1Y`) or `irregular` (an irregular event) | Shown as unknown |
| `fields[]` | The values a row has. `name` (lowercase letters, digits, `_`), `type` (`decimal`, `integer`, `string`, `boolean`), `unit` (the name of the unit; an open list), `description` | Not used if `fields` is empty |
| `publication.stamped` | Whether a row carries a publication time `published_at` | Taken as not carried |
| `publication.lag` | The source's rule that "it is usually published this width of `period` later" (a width of ISO 8601). It is material for making past rows with no publication time readable, and is used only when a person chooses to use it. Display only for now (the entrance to choose it is not implemented) | None |
| `publication.availability` | The first time a published value may be read. `next_day` (from the day after publication) or `instant` (from the time of publication). QRP keeps it with a copy of the declaration, and the reader applies it by the clock of its own market (§4.8). Other values are not used (`AVAILABILITY_NOT_USED`) | `next_day` |
| `storage.sealed` | Whether the stored file is encrypted (the same mechanism as [data.md](data.md) 4.14) | Encrypted if `terms.storable` is `CONDITIONAL`, plain if `YES` |
| `schedule.daily` | Whether it may be taken in the daily round of intake. What is actually taken is only what a person turned on on the screen. Display only for now | Only when taken by hand |
| `history_from` | The first `period` that can be taken. Display only for now | The first is not known |
| `access`, `rate_limit`, `terms` | The same as §3.3 (if absent, the value of `spec.data`; `terms` falls further back to `spec.terms`) | The same as §3.3 |

- **QRP does not fill in what is not written** (the same as §3.3). A dataset with an `entity.kind`, `shape` or `type` it does not know is shown as "not used" with a reason (`SHAPE_NOT_USED`, `ENTITY_NOT_USED`, `PERIOD_NOT_USED`, `FIELD_TYPE_NOT_USED`, `AVAILABILITY_NOT_USED`, `ACCESS_NOT_GRANTED`). When the `id`, the `name` of a field or the name of the provider cannot be the name of a relation or a column (not usable characters, duplicates, or the same as a column QRP adds itself: `entity`, `usable_from`, `period`, `period_end`, `published_at`, `fetched_at`, `batch`), it is `NAME_NOT_USED`. It is also `NAME_NOT_USED` when the name of the provider is the same as the name of a source QRP reads itself (`jquants`, `jpx`, `boj`, `ecb`, `cftc`, `bis`; QRP holds the relation of that name; [data.md](data.md) §4.24).
- **Do not hard-code the use**: frequencies from seconds to years and irregular, and targets from instruments, currencies, pairs and the whole to free keys, are declared in the same form. Daily bars and a particular market are not assumed.
- **Conditions of storing** are the same matching as §3.3 (`terms.storable`). A dataset whose `storage.sealed` is true is not taken in on a machine where the encryption of the Data Plane is off (`SEALING_OFF`).
- **QRP decides the time from which a value may be read** (§4.8). What the provider states (`published_at`, `lag`) is material, and QRP stamps the time it fetched.

### 3.5 Account rules (`account_rules`, optional; 2026-12-13)

Of the rules a company imposes on an account, those that affect trials and the quantity of Paper are declared by the provider as far as it knows them. You need not write it (a provider that does not write it behaves as before).

```
"account_rules": {
  "proceeds": "next_decision | same_morning",
  "margin": {"margin_rate": 0.30, "margin_rate_leveraged": 0.60, "min_margin_jpy": 300000,
             "maintenance_rate": 0.20, "interest_rate": 0.028, "term_months": 6},
  "as_of": "2026-12-13" }
```

| Item | Meaning |
|---|---|
| `proceeds` | Whether the expected proceeds of a sale before it is filled count toward the buying power of the same morning's purchases (`same_morning`) or not (`next_decision`) |
| `margin.margin_rate` | The consignment margin rate of a long margin position (a number above 0 and at most 1) |
| `margin.margin_rate_leveraged` | The consignment margin rate of leveraged and inverse ETFs and ETNs |
| `margin.min_margin_jpy` | The minimum margin (yen, an integer) |
| `margin.maintenance_rate` | The minimum maintenance margin rate |
| `margin.interest_rate` | The interest rate for the buyer (per year) |
| `margin.term_months` | The deadline of repayment (months) |
| `as_of` | The day the company's rules were read (`YYYY-MM-DD`) |

- **Leave out an item you do not know.** Do not fill it with `null` or a default number. QRP does not make up an omitted item (it becomes what the user writes in the request or the default of [quantity-engine.md 4.1b](quantity-engine.md), and if the interest rate is in neither the run is refused).
- Numbers are written as JSON numbers (not strings of amounts like the balance of an account). If there is an item it does not know, the whole declaration is treated as unreadable and the run is refused (it does not use only a part).
- How it is used ([quantity-engine.md 4.1c](quantity-engine.md)): when you write the name of a provider in `account_spec.from` of the request of a trial or Paper, the Service reads this declaration from the `spec` that the **approved** provider has now (the one while connected, or the last one seen if it is cut). It does not call the provider for it. A provider that is not approved or has never connected gets a 400. The values taken stay in the run as a copy, so the result of a run that was made does not change if the declaration changes later.
- The declaration is a report of fact, and QRP does not match it against the company's pages. Where the values come from and their date (`as_of`) are the provider's responsibility, and QRP records `from` (the name of the provider) and `as_of` in the run.
- A company whose rules differ by account (rates differ by the kind of account, for example) cannot be declared in the present form [not started]. The rules of short selling (reverse daily fee, stock lending fee) are not held.

### 3.6 Reserved fields (`state`, `requires`; **reserved, not implemented**; 2026-12-29)

Only the names are reserved. **Writing them does nothing by itself.**

- `state` (an optional field of `spec`: `{"version": …, "min_readable": …}`): the name of the field in which a provider declares, **independently per connection**, the version of what it **stores itself** (for example the place where it keeps raw originals, outside the Data Plane) and the smallest version it can read. **The present QRP does not read this field; writing it triggers no version check, no confirmation before an update and no refusal before writing (it is ignored).** A QRP, SDK or conformance check that does not know the field ignores it too and does not treat it as an error. It starts to act only when a QRP that reads the field is released; from then on a connection without `state` is treated as "unknown to manage" (not assumed to store nothing), and a `state` that is too new to read, or can be read but not written safely, is refused without writing anything. The form and behaviour are decided in the specification of that version.
- `requires` (an optional field of `spec`: an array of feature names): the name of the mark by which a receiver that does not know a feature **refuses to start**. **The present QRP does not read this field and starts even when a feature is unknown.** Do not read it as protected just because it is written.
- It is placed in `spec` only, not in `provider.json` (the declaration file refuses fields it does not know, so the present QRP could not read it before approval).
- Why it is reserved: if outside authors start using a field of another name after the SDK is published, it cannot be fixed afterwards.

## 4. Methods

"The stage that allows it" means that QRP does not call that method below that stage. **A provider does not trust the stage, and itself too refuses what is outside its credentials** (two keys).

| Method | Stage that allows it | Feature required |
| --- | --- | --- |
| `hello`, `spec`, `ping`, `shutdown` | 0 | — |
| `accounts.list`, `account.balance`, `account.positions`, `orders.list`, `fills.list` | 1 | The `features` of the same name |
| `subscribe`, `unsubscribe` | 1 | `events` |
| `orders.place`, `orders.cancel` | 2 and up | The `features` of the same name |
| `orders.amend` (§4.7, optional) | 2 and up | `amend` of `orders.place` |
| `market.snapshot`, `market.history` | 1 | The feature of the same name of `markets.<market>` |

### 4.1 `ping` and `shutdown`

- `ping` → `{"at": "…"}`. QRP calls it at a fixed interval, and when it does not return several times in a row it is treated as a disconnection (of the process for a spawn, of the connection for an attach). **While a long read (`data.read`, `market.history`: a call that the provider cuts at a time of its own and continues with a cursor) is being waited for, within that call's own time, QRP sends no `ping` and counts none** (a provider that handles one request at a time cannot answer a `ping` during a long read, and that is not a disconnection). No other call (order, cancel, query, subscription) excuses anything, and while an order is in flight nothing is excused, a read beside it or not. The excuse is cut off at the time (30 seconds) of the oldest call the provider has not answered. Notifications that the provider goes on sending do not extend it (only an answer moves it on), and neither do calls that follow one another. After one `ping` has been missed, nothing is excused. A read that is not answered in time is a timeout, and after it one `ping` not answered is enough to treat the connection as cut. A provider that stopped is found within these times at most (the default timing: a `ping` every 10 seconds, 5 seconds to answer, 30 seconds for a call). With no call in flight: about 15 to 25 seconds, as before; the same while an order, cancel, query or subscription is in flight. When it stops while a long read is being waited for: about 45 seconds (the read's 30 seconds, up to 10 seconds to the next `ping`, 5 seconds to wait for it). Only when a long read comes within 10 seconds after it stopped (before the next `ping`): about 55 seconds. A provider that goes on answering `ping`s is taken as alive (as it always was).
- `shutdown` → end after returning the response. If it does not respond, it ends at EOF.

### 4.2 Reading accounts

- `accounts.list` `{}` → `{"accounts": [{"account": "…", "label"?: "…", "env": "REAL | PAPER | SIMULATED | UNKNOWN", "currencies": ["USD", "JPY"], "base_currency": "USD", "trade_access"?: {"JP": "GRANTED", "US": "DENIED"}, "kind"?: "…", "sub_accounts"?: […], "identified"?: true, "account_settings"?: {…}, "unavailable"?: {"<field>": "<reason code>"}}], "as_of": "…"}`. The list of **accounts the provider can see** (the entrance by which QRP knows the accounts).
  - `account` is an opaque string (it can contain an account number). Pass it as it is as the `account` argument of `account.balance` and the others later. The screen shows only its last digits, and it does not appear in logs, on the LAN, at the remote entrance or in MCP.
  - `env` is **a fact the provider declares**, and QRP does not guess (write the basis in `note` of the provider's `spec`). Do not take `UNKNOWN` as a real account and go on. `SIMULATED` is a mock account inside the provider. The screen does not rephrase it with judgment words ("safe", "live").
  - The values of `trade_access` are `GRANTED | DENIED | UNKNOWN`. `identified: false` is for when an account number cannot be had and you can only say "the account logged in" (the default is `true`). `account_settings` is a declaration of per-account settings (for example, a difference in the minimum unit).
  - **Leave out a field you cannot get.** Do not fill it with `null` or `0` (AGENTS.md §5). Add the reason for an omitted field to `unavailable` of that row (with a reason code, such as `{"buying_power": "NOT_READY"}`). With this, "not declared", "could not be read" and "the value is 0 / none" can be told apart.
- `account.balance` `{"account"?: "…", "refresh"?: true}` → `{"balances": [{"currency": "JPY", "cash": "…", "buying_power"?: "…", "net_liquidation"?: "…", "unavailable"?: {…}}], "as_of": "…", "method": "auto | declared"}`.
  - **`as_of` is the time the provider received the company's value** (not the time it was asked). A provider that holds the latest value by subscription need not ask the company at every query, and may return the value it holds with its `as_of`. Make `as_of` the oldest time of receipt among the fields used.
  - `refresh: true` is an optional request to "take the latest again before returning". Within the company's limit (the minimum interval) the provider does not take it again, and `as_of` does not change.
  - Rows are split by currency. QRP **does not convert to yen**. A field that only the row of the base currency has (such as buying power) is left out of the rows of other currencies.
  - The `data` of an `account` notice has the same form as this response (`balances`, `as_of`, `method`, with `account` added if there are several accounts). You may push it when an update arrives (the thinning interval is the provider's setting and is not in the specification). The truth about the state is the query.
- `account.positions` `{"account"?: "…"}` → `{"positions": [{"instrument": {…}, "quantity": "…", "avg_price": "…"?, "market_value"?: "…", "currency": "JPY"}], "as_of": "…"}`. A company that distinguishes margin positions from cash may add `kind` (optional). `market_value` is optional (when it cannot be returned it is read from the market features of the declaration).
- `account` names the account of a company that has several accounts (a value `accounts.list` returned). Omitting it means the one default. If there are several and none is named, `ACCOUNT_AMBIGUOUS` (`retryable: false`). A provider that does not declare `accounts.list` handles only the one default account.

### 4.3 Orders

An order is identified by `client_id` (which QRP gives deterministically).

- `orders.place` `{"client_id": "…", "account"?: "…", "instrument": {…}, "side": "BUY | SELL", "quantity": "100", "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"}, "decision_day": "YYYY-MM-DD"}` → the record of the order (below).
  - **Idempotent**: for the same `client_id` it does not place a new one but returns the existing record. If it cannot be mapped onto the company's mechanism (`idempotency: none`), make it possible to find the same `client_id` with `orders.list`. For an order it sends for the first time only after writing "sent" in the ledger, QRP adds `x-first_send: true` (that `client_id` is never sent again). Then the provider may skip the company-side check for a duplicate. It keeps the check for a `client_id` that the same process sent (a receiver may ignore it if it does not know it).
  - An `order_type` that is not declared, a quantity that is not a multiple of `min_unit` and the like get `error.code = "ORDER_NOT_ALLOWED"` (`retryable: false`). QRP makes the same check beforehand.
- `orders.cancel` `{"client_id": "…"}` → the record of the order. A state that cannot be cancelled gets `error.code = "CANCEL_NOT_ALLOWED"`.
- `orders.list` `{"day"?: "YYYY-MM-DD", "client_id"?: "…"}` → `{"orders": [record…], "as_of": "…"}`. **The truth is the query**: when a state becomes unknown (a send timed out, a reconnection), QRP checks with this and does not blindly resend. `day` is a calendar day in Japan (it changes at 0:00 there); QRP passes a date in Japan time whether or not the screen asked for a day.
- **The record of an order**: `{"client_id", "broker_order_id"?, "instrument", "side", "quantity", "order_type", "state", "filled_quantity", "avg_price"?, "reason"?, "updated_at"}`.
  - `expires_at` (optional, **default**, 2026-12-04; so that an expiry is not overlooked in long operation): the earliest time (UTC RFC 3339) at which the company may cancel the order on its own expiry. If the company has no expiry or it is not known, do not write it. IFD and IFDOCO have `x-legs[].expires_at` for each leg. The company's original value may be kept in an `x-` field (gmo-fx has `x-expiry_raw`). QRP holds no number of days per company and reads only this value ([live.md](live.md) §4). If the company's expiry is only a date, move it to the time of the earlier side (for GMO Coin it is 06:00 Japan time on that day. An order that closes an IFD or IFDOCO is cancelled 30 days after the new position was filled, and other orders 30 days after they were placed [GMO Coin FAQ, checked 2026-12-04]).
  - `x-from_memory` (optional, **default**; a boolean on the record): a provider that did not read the record again from the broker but kept it in memory writes `true`. What a kept `x-legs` says of the legs can be old after the legs were cancelled at the broker's screen, so QRP does not count the `x-legs` of a marked record as "a leg is waiting" (in the check before a manual stop-loss or take-profit is attached for FX, and in the `guards` of the confirmation for making the ledger again). The `x-legs` of a provider that does not mark are counted as they are written. A mark may be put only when the legs of that record are also shown by another row read again from the broker (a row of a leg), or when it is known that no leg waits. If the legs are said only in this record and it is marked, the legs that wait are not counted.
- `state`: `PENDING` (accepted, not filled) / `PARTIALLY_FILLED` / `FILLED` / `CANCELLED` / `REJECTED` (the company's reason in `reason`) / `EXPIRED` / `UNKNOWN` (sent, and the result is not known). The provider may decide `UNKNOWN`, and QRP also treats a send that timed out as `UNKNOWN` on its own.

### 4.4 Fills and market data

- `fills.list` `{"cursor"?: "…", "day"?: "YYYY-MM-DD"}` → `{"fills": [{"fill_id", "broker_order_id", "client_id"?, "instrument", "side", "quantity", "price", "fee"?: "…", "at"}], "next_cursor"?: "…"}`. `cursor` is **opaque** (only the provider interprets it). None (`null`) means everything of the day. `fill_id` is unique within the company and is the same however many times the same fill is returned (the consumer takes it in idempotently). It can hold partial fills, several fills, expiries and unfilled orders.
- The **form** of `market.snapshot` (`{"keys": […]}`, not more than `max_keys`) is not decided [Reserved]. Only the `access` and `terms` of the declaration (§3.2) are effective, and the method may return `METHOD_NOT_FOUND`.
  - **A provisional form** (2026-11-25, the form QRP reads now; not yet a promise of a version): `{"keys"?: [instrument]}` → `{"quotes": [{"symbol", "bid", "ask", "t"}], "as_of"}`. `bid` and `ask` are decimal strings and `t` is the time of that rate (RFC 3339 UTC, fractional seconds allowed). Without `keys`, all the declared instruments. QRP reads this for currencies (`markets.FX`) and shows it on the screen with `GET /api/fx/ticker` (it does not store it; [qql.md](qql.md) 2.9d). There is no sample of this form in `mock` yet (`mock` declares `market.snapshot` as DENIED). What speaks it is the bundled currency provider (implemented in gmo-fx 0.2.0), whose source you may not be able to read. Only the sentences of this section are the specification. `market.history` was decided in 0.2 (§4.5).

### 4.5 `market.history` (0.2)

```
→ {"method": "market.history", "params": {"dataset": "fx.m1", "symbol": "USD_JPY", "granularity": "MIN1",
     "from": "2026-11-20T00:00:00Z", "to": "2026-11-21T00:00:00Z"}}
← {"result": {"rows": [{"t": "2026-11-20T00:00:00Z",
                        "bid": ["154.321", "154.330", "154.318", "154.325"],
                        "ask": ["154.323", "154.332", "154.320", "154.327"]}, …],
              "next_from": "2026-11-20T12:00:00Z", "final_through": "2026-11-20T21:00:00Z"}}
```

- Return the bars with `from <= t < to`, in ascending `t`, with no duplicates. `t` is **the start of the bar** (UTC, RFC 3339). Data that a company holds by the end of the bar is converted to the start by the provider. Even if the day boundary differs by company (for example 6:00 Japan time), the provider converts it to UTC times and returns them.
- A row has the sides you declared in `sides`, under lowercase names (`trade`, `bid`, `ask`). Each side is `[open, high, low, close]`, with values as **decimal strings** (not JSON numbers). The values you declared in `fields` (such as `volume`) go in the field of the same name as decimal strings.
- **Make no row for a bar with no value** (weekends, pauses, bars the source does not have). Do not fill it with the previous value. Do not make a row with only one of the sides you declared.
- When it cannot return everything at once (it exceeds `max_span_s`, the company's limit and so on), tell where the rest continues from, as far as it returned, with `next_from` (`from < next_from <= to`). Without `next_from`, it has answered up to `to`.
- `final_through` (optional): the bars that begin before this time **no longer change**. QRP stores only finalized bars, stops before a bar that is not finalized, and asks again from there at the next fetch. If you do not write it, QRP takes a bar as final once that minute has ended.
- A failure has the form of §5.1. A mistake in a period or a name is `INVALID_PARAMS`, a dataset or a bar you did not declare is `NOT_SUPPORTED`, and the company's rate limit is `RATE_LIMITED` (`retryable: true`).
- QRP calls at the interval of `rate_limit` (once a second if there is no declaration). The provider also keeps the limit by itself (two keys).
- **Operations on the QRP side** (127.0.0.1 only; not shown to the LAN, the remote or MCP): `POST /api/providers/{name}/history`. No body (`{}`) = the list of datasets (the facts of the declaration and the target `relation` or `not_used`). `{market, id, symbol, from?, to?}` = the plan (read only: the period, the number of requests, the time needed, the last stored bar and the conditions of storing). Further, `fetch: true` and `human_confirmed: true` (and `terms_confirmed: true` if the conditions of a conditional store are not yet confirmed) = one round of intake (at most 20 requests or 10 seconds), and the caller repeats it until `done` is true. The start of the period is `from` if there is one, otherwise the time the previous intake reached (`history.<market/id/symbol/bar>.through` of `state.json`), otherwise `from` of the declaration. The end is `to`, otherwise now. One round is published as one view (receiving the same value again changes nothing; [data.md](data.md#413-fxの1分足fx_bar_m1)). `untraded` in the answer is the number of bars of trades (`crypto_bar_m1`) whose volume was 0 (the bars are stored as told; [data.md](data.md#422-暗号資産の1分足crypto_bar_m12026-12-10); 0 for currency intake). For bars of trades, a row without `trade` or `volume` is also `PROVIDER_BAD_ANSWER`. When the answer does not fit the specification (a row outside the period, the order, a value that is not decimal, a missing declared side), nothing of that round is stored and the result is `PROVIDER_BAD_ANSWER`. The commands are `qrp provider history <name>` (the list), `qrp provider history <name> <market> <id> <symbol> [--from time] [--to time]` (the plan), and `--yes` (intake; for a conditional store `--terms-ok`).

### 4.6 and 4.7 Opening and closing positions, resting orders, `orders.amend`

Not yet translated. Read §4.6 and §4.7 of [provider.md](provider.md). A read-only or market-data provider does not need them.

### 4.8 `data.read` (0.4)

```
→ {"method": "data.read", "params": {"dataset": "retail.footfall.d1", "entities": ["7203"]?,
     "period_from": "2026-12-01"?, "period_to": "2026-12-11"?, "cursor": "…"?}}
← {"result": {"rows": [{"entity": "7203", "period": "2026-12-10", "fields": {"visits": "1234"},
                        "published_at": "2026-12-11T06:00:00Z", "source_ref": "…"}, …],
              "next_cursor": "…", "complete": true}}
```

- A row is an **observation**: of what (`entity`), for when (`period`; for a value with a width, the start, and the end in the optional `period_end`), and the values (`fields`). The values of `fields` are of the declared type: `decimal` and `integer` are **decimal strings**, `string` is a string, `boolean` is a JSON boolean. **Do not put in a value you were not told** (do not fill it with 0 or a previous value; leave out the field).
- `published_at` (optional, UTC) is the time the source says "it was published at this time". If you do not know it, do not put it (do not put an estimate). `source_ref` (optional) is where that row came from (the number of a document and the like).
- **A restatement is a new row**: when the value of the same `entity` and `period` is corrected at the source, return a row with the corrected value. QRP keeps the earlier row and adds. A row that says nothing new is not added (what it is compared with is "only adds" of data.md §4.23).
- **`cursor`** (an opaque string): if you pass the `next_cursor` of the previous answer, only the rows published or restated at the source after that are returned. If `complete` is true, everything there is now has been returned. If false, ask for the rest with `next_cursor`. A source that cannot hold a `cursor` does not return `next_cursor`, and QRP asks with `period_from` and `period_to` (`period_from <= period < period_to`).
- The order of rows: when asked by `cursor`, the order published at the source; when asked by period, ascending `period`. If the same `entity` and `period` appear twice in one answer, the later one is newer.
- Failures, rate limits and the two keys are the same as §4.5 (a dataset not declared is `NOT_SUPPORTED`, a mistake in a period or a name is `INVALID_PARAMS`).
- **What QRP adds** (a provider cannot add them): the time it received `fetched_at`, the number of the intake `batch`, and the first time it may be read `usable_from`. The rules are in [data.md](data.md) 4.23.
- **Operations on the QRP side** (**implemented**, 2026-12-12; 127.0.0.1 only; not shown to the LAN, the remote or MCP): `POST /api/providers/{name}/data`. The same style as the history entrance of §4.5.
  - No body (`{}`) = the list of datasets (the facts of the declaration and the target `relation` or `not_used`).
  - `{id}` = the plan (read only: the target, the number of stored rows, whether there is a continuation from last time `continues`, the conditions of storing and whether they are confirmed, and whether it cannot be taken in because encryption is off, `sealing_off`). The number of requests is not known until the source answers, so it is not estimated.
  - Further, `fetch: true` and `human_confirmed: true` (and `terms_confirmed: true` if the conditions of a conditional store are not yet confirmed) = one round of intake (at most 20 requests, 10 seconds or 100,000 rows, whichever comes first). The caller repeats it until `done` is true. One round is published as one view, and not published if there are no rows to add. The answer has only numbers (`calls`; the rows received `received`; the rows added `rows`; the rows not added because the value was the same `same`; the rows with no publication time `unstamped`; of those, the rows not read `held`; `view`; `done`), and returns no values.
  - **How the continuation is held**: the source's `next_cursor` is kept in `data.<id>/v<version>.cursor` of `state.json`, and the next intake asks from there. For a source that does not return `next_cursor`, it asks with the last `period` received before as `period_from` (it receives that `period` once more and does not add the same value).
  - **The past and the usual intake**: rows before the intake of that dataset first reached `complete`, and rows read again by naming a period, are the past. The continuation after it reached is the usual intake (`caught_up` of `state.json`). `usable_from` is decided differently for the two (data.md 4.23).
  - **Reading again by naming a period**: with `period_from` and `period_to` (either is enough; `YYYY-MM-DD` for a series of dates, UTC RFC 3339 for a series of times), that period is asked for. The continuation it holds is not moved. If one round does not finish it, call again for the same period with the `next_cursor` of the answer as `cursor`.
  - QRP does not add `entities` for now (it asks for all the keys of the dataset).
  - Refusals: a dataset not used according to its declaration is 409 with the code of the reason; a declaration that cannot be stored is `TERMS_NOT_STORABLE`; when the conditions need to be confirmed, `TERMS_CONFIRMATION_REQUIRED`; and when encryption is off for a dataset declared to be encrypted, `SEALING_OFF` (the source is not asked). When the answer does not fit the specification (a value not declared, a value of a wrong type, a row outside the period, a `cursor` that does not advance), nothing of that round is stored and the answer is 502 `PROVIDER_BAD_ANSWER`. When the declaration does not match the form stored before, 409 `DECLARED_SCHEMA_CHANGED`.
  - The commands are `qrp provider data <name>` (the list), `qrp provider data <name> <id> [--period-from period] [--period-to period]` (the plan), and `--yes` (intake; for a conditional store `--terms-ok`).
  - The log is one line `provider_data` for each round (numbers and times only; no values).

## 5. Failures and idempotency

### 5.1 The form of an error

`error` is `{"code", "message", "retryable", "needs_human", "detail"?}`. `code` is an open list (capital letters, digits, underscores). **The provider always writes `retryable` and `needs_human`** (QRP does not interpret `code`, and decides the next move by these two).

| Class | `retryable` | `needs_human` | Example `code` |
| --- | --- | --- | --- |
| Temporary (connection, timeout, congestion) | true | false | `CONNECT`, `TIMEOUT`, `RATE_LIMITED`, `NOT_READY`, `SESSION_BUSY` |
| Refusal (rules, unit, qualification) | false | false | `ORDER_NOT_ALLOWED`, `BROKER_REJECTED`, `READ_ONLY_STAGE`, `ACCOUNT_AMBIGUOUS` |
| Waiting for a person's action | false | true | `AUTH_REQUIRED`, `TRADE_LOCK`, `TERMS_ACCEPT_REQUIRED` |

- `NOT_READY`: the provider cannot accept a write, because it is connecting for example. **Do not quietly queue it.** QRP leaves the draft order on the screen, not sent.
- The first standard `code`s (0.1): `PROTOCOL_MISMATCH`, `SESSION_BUSY`, `METHOD_NOT_FOUND`, `INVALID_PARAMS`, `NOT_READY`, `CONNECT`, `TIMEOUT`, `RATE_LIMITED`, `READ_ONLY_STAGE`, `ACCOUNT_AMBIGUOUS`, `ORDER_NOT_ALLOWED`, `CANCEL_NOT_ALLOWED`, `BROKER_REJECTED`, `AUTH_REQUIRED`, `TRADE_LOCK`, `TERMS_ACCEPT_REQUIRED`, `INTERNAL`. Adding one is a MINOR.

### 5.2 The enforcement of stages

- The upper limit of a stage is **held by QRP**. It is not raised by the provider's own report. A provider must be able to start with credentials below `hello.stage` (such as read-only API rights), and it refuses a write with `READ_ONLY_STAGE`.
- QRP always checks the following before sending (the provider may refuse them itself as well): only orders in an approved draft; the limit amount per order and per day; nothing but `MARKET_OPEN` is sent; a multiple of `min_unit`; nothing is sent after `cutoffs`; nothing is sent if there is a sign that operation is stopped; nothing is sent if the decision day is older than the exchange's expected day ([operations.md](operations.md#6-データの最後の日と今日の差free実注文の入口)).
- Every order and fill is appended to QRP's **operation ledger** (the origin is `provider:<name>`). A row of the ledger is not corrected; it is cancelled and entered again.

### 5.3 A send that timed out

When `orders.place` ends with an unknown result by a timeout or a disconnection, QRP treats the order as `UNKNOWN` and checks it with `orders.list` (`client_id`) **without resending**. A provider that cannot map idempotency onto the company's mechanism (`none`) is responsible for leaving `client_id` in the company's remarks and the like, so that it can be checked in the list.

## 6, 7. States as QRP shows them; notifications and recovery

Not yet translated. Read §6 and §7 of [provider.md](provider.md). You need §7 when you distribute market data by subscription (refused subscriptions, reconnecting when the market goes silent, `epoch` and `seq`).

## 8. What QRP promises (for those who write providers)

- It does not branch by the name of a company. The screen and the matching are decided only by the fields of `spec`.
- Orders are placed only from approved drafts. The AI (MCP) is given no order feature (on the premise that a provider is not registered as an AI client).
- Market data is not made persistent (only a window in memory; what is outside the window is thrown away). Exceptions: 1-minute bars made from the currency `market.quote` are kept in `fx/live/` only for a provider whose storing conditions a person has checked (decision 2026-11-25; [qql.md](qql.md) 2.9e). The `market.ticks` (trades) of crypto assets are kept in `crypto/ticks/` only for a provider whose storing conditions a person has checked, and only when a person started it (decision 2026-12-15, a rolling 365 days; [qql.md](qql.md) 2.9h). Market values are not put in logs. They are not put in a form other people can see either (including the distributed build).
- It neither stores nor relays credentials. For a company whose gateway holds the login, what the provider holds is only the destination (host, port, the choice of account). For a company that needs a key, the provider puts it in its own directory in a form only the person can read.
- The results of the daily computation, the Backtest and Paper do not change because a child process failed.

## 9. The terms declaration (`terms`)

Declare, **as facts**, the vendor's terms on storing, deriving from, feeding to an AI, and sharing market data. QRP **does not check the declaration** (it is the writer's responsibility). It is shown on the screen, and matched as the conditions under which the operations of storing, deriving, feeding to an AI and sharing become effective (the matching is made effective when that feature exists). The values are the three-valued `YES`/`NO`/`UNKNOWN`, and `CONDITIONAL` with conditions. `UNKNOWN` is not counted as satisfied.

```
"terms": {
  "compute_ok":     "YES",              // computing indicators and showing on the screen without storing
  "storable":       "UNKNOWN",          // whether the market data received may be stored on disk
  "retention_days": null,               // the upper limit of the period storing is allowed (days). null if none is set, UNKNOWN if one is set and not known
  "derived_storable": {"aggregate_bars": "UNKNOWN", "statistics": "UNKNOWN"},
  "delete_on_cancel": "UNKNOWN",        // ALL_COPIES / RECONSTRUCTABLE_ONLY / NONE / UNKNOWN
  "redistribute":   "NO",               // sharing with a third party, family or acquaintances
  "ai_use":         {"value": "CONDITIONAL", "conditions": ["for my own analysis", "a setting where it is not used to train the AI"]},
  "source": [{"clause": "Terms of use, Article 8 paragraph 1", "document": "…", "version": "2026-01-19", "read_on": "2026-11-11",
              "read_by": "…", "level": "TEXT | SUMMARY | NOT_READ", "basis": "QUOTE | READER_INFERENCE", "note": "…"}] }
```

- Every field may take the form `{"value": "CONDITIONAL", "conditions": […]}` (`ai_use` above). A value with no conditions may be abbreviated as a string.
- The default for the whole account is `spec.terms`, and the field of each feature (`markets.<market>.<feature>.terms`) overrides it.
- `source` is a required field of facts (the clause, the version, the day read, who read it, how reliable the reading is, and whether it is a quotation or an inference). No evaluation is added. A revision of the terms is the notice `spec.changed`.
- Whether the conditions of `CONDITIONAL` are met is a fact of an environment QRP cannot verify, so QRP holds **a record that the user confirmed it** (when, and what). QRP never judges automatically that it is met.

## 10. Placement and start (how a provider is delivered)

This section is translated in part. **Translated:** where the files go, the declaration file `provider.json` and its fields, approval, the API of the screen, and connection management. **Not yet translated** (read §10 of [provider.md](provider.md)): the carrying over of approval to a new version of a bundled provider, the details of the screen, and §10.1 (`install` and `launch`, where QuantsDig prepares and starts a provider; only needed for a provider that QuantsDig installs dependencies for or starts as a resident program).

- **Default** (2026-12-10): the distributed build carries copies of this specification, the guide for building one (docs/provider-guide/), the template, and the mock and checking tools in `provider-kit/` (`scripts/provider-kit.mjs`; the same layout as the repository, and `provider-kit.md` with everything in one file). The MCP skill `provider-build` ([runtime.md](runtime.md) §1.3) tells an AI where it is. This specification and the guide reach users as part of the distribution, so they do not name who decided, quote anyone's words, name the people in charge of the work, or give the paths of design notes (`scripts/provider-kit.mjs check` checks it, run by `scripts/check.sh handbook`). A decided matter is written as "decision (date)". Reason: so that users who cannot see the repository, and their AI, can build a provider of their own. A reference implementation whose company's rules forbid third-party programs, such as kabu, is not put in the copy.
- **The declaration file of a provider (with its start command) is placed by the user, by themselves, in the settings area of the data root.** The start command cannot be set from the HTTP API, the screen or an AI (it would be running an arbitrary command). The screen only **shows** the `spec` of a registered provider.
- The minimum of the declaration file (`provider.json`): `{"name", "version", "protocol": {"min", "max"}, "command": ["…"], "needs": ["…"]}`. `command` may be written separately for each OS. The destination (host, port, the choice of account) is written in separate settings and **must not contain a secret**. [Proposal]
  - **Default** (2026-11-21, the implementation of the client on the QRP side): the added fields are `transport` (`{"kind": "stdio"}` = QRP starts a child process [when omitted] / `{"kind": "uds", "path": "…"}` = QRP connects, on the same PC, to a provider that stays resident; a relative path is from the directory of the declaration file, and a path that begins with `~/` is under the user's home [`HOME`; `USERPROFILE` on Windows; 2026-12-03, because `HOME` did not exist in a check on Windows and the declaration could not be read]; do not write `command` for uds), `params` (`[{"name", "label"?, "kind"?, "default"?, "choices"?, "optional"?}]` = the declaration of the names of destinations; `kind` is `text` [when omitted], `host`, `port`, `int`, `choice` [needs `choices`], or `secret` [2026-11-26; an API key and the like; `default` and `choices` cannot be written, it cannot be written in `{name}` of `command` or `launch.command`, and the value is a single word with no spaces], and QRP checks the form of the value; without `default` or `optional` a value is needed [it does not start until it is set]; `optional: true` [2026-12-28; only a `secret` may have it] marks a value the provider can start without, for a provider such as gmo-fx that works without the key and gets its account features only when the key is set; `label` is the display name on the screen; `{name}` in `command` is replaced with the value of the setting; values are outside the object of approval, and without a value or a default it does not start), and `env_pass` (the names of environment variables passed to the child process; nothing else is passed; only the `PATH` that the search for the executable needs [and `SystemRoot` on Windows] is always passed). `command` is `[…]` or `{"windows": […], "unix": […]}`. A field it does not know is refused when read (so that a misspelling is not quietly overlooked). The object of approval is the sha256 of the bytes of the declaration file, and if even one byte changes it goes back to unapproved.
  - **Default** (2026-12-05, from the check of communication): the added optional field `hosts` is an array of the host names the provider communicates with (`["api.example.com"]`). They are host names of only lowercase letters, digits, `-` and `.`, and a URL, a port, a path or `*` cannot be written (if one is written, the declaration is not read). At most 16. A missing field means "not written", and `[]` is the declaration "it goes nowhere outside". **QRP does not restrict communication by this field** (a provider is a separate program running with the user's authority, and there is no mechanism to restrict it). It is only shown, as the writer's declaration, in `hosts` of the list `GET /api/providers` (null if absent) and on the approval screen. It is material for the person who approves, and adding or changing the field changes the fingerprint and returns it to unapproved (also in the carrying over of approval of a bundled provider, `hosts` is compared). For a bundled declaration, it is added all at once when the version is raised and a person approves again (the field alone is not added to take the approval off). An earlier version of QRP that does not know this field does not read a declaration that has `hosts` (because it refuses fields it does not know). How to take it back: make it stop reading the field (`hosts` in `manifest.rs`).
  - **Default** (2026-12-11, to move currencies on a screen made for filming): the added optional field `synthetic` (a boolean; false if absent) is the writer's declaration that the values it streams are made up (synthetic). QRP connects a provider with true **only in the data root of synthetic data for filming (marked `SHOWCASE`; [runtime.md](runtime.md#161-人に見せる画面用の合成データ2026-11-25)) and in the place of synthetic data at installation (the hub whose data root is the marked `demo/`; 2026-12-16, [runtime.md](runtime.md#16-合成データのデモ))**. In other data roots it does not start even when approved, nor at start time, and `start` is 409 `PROVIDER_SYNTHETIC`. The values that flowed remain in files as real-time bars and tick records, so this is a guard against putting them beside the values of the real market. It is shown in `synthetic` and `connectable` (whether it can connect in this data root) of the list. The declaration is the writer's own report, and QRP does not check whether the values are synthetic. The sample is `examples/provider-synth-fx/`.
  - **Default** (2026-11-26): the value of a secret (`kind: "secret"`) is not written in `state.json` but placed in `<data root>/providers/<name>/secrets.json` in a form only the person can read (0600 on unix, an ACL for the person only on Windows). A file that is not the person's alone is not read (it is treated as having no value). A secret is put in neither the distribution nor the declaration, and the person types it on each PC. An item of the list does not show the value but only `secrets` (`{name: whether it is set}`), and it is not in `values` either. With `values` of `POST /api/providers/{name}/settings`, omitting the name of a secret keeps the present value, `null` deletes it (400 `PROVIDER_PARAM_INVALID` if it is required), and a string replaces it.
  - **Default** (2026-11-26): for a bundled declaration (`plugins/`), if the head of `command` or `launch.command` is a name with no separator such as `/`, and a file of that name exists in the same directory as QRP's executable, that one is started. If not, it is searched for in `PATH`. This is to start a provider bundled in the distribution (such as `qrp-provider-gmo-fx`) without changing `PATH`. A declaration the user placed is searched for in `PATH` as written.
  - **Default** (2026-11-26): when a bundled one and one the user placed have the same name, **the one the user placed is used**, and the bundled one is not read and is put in `issues`. A provider that was placed by hand and is working is not quietly replaced by an update of the distribution (a new bundled version has no approval or key, so replacing it would stop it). To move to the bundled one, remove the declaration the user placed and search again.
- **Default** (2026-11-21, the implementation of the connection management on the QRP side): where it is placed: what is bundled with the release is `plugins/<name>/provider.json` next to the binary, and what the user places is `<data root>/providers/<directory>/provider.json`. The name (`name`) is unique, and one that overlaps is not read but put in `issues` of the list (when a bundled one and the user's overlap, the user's is used; above). The approval and the values of destinations remain in `<data root>/providers/<name>/state.json` (`approved` = {fingerprint, time}, `values`), and if you delete it it goes back to unapproved. The state of approval is one of three: unapproved / changed (the approved fingerprint and the present one differ) / approved, and it is **a separate axis from the state of connection (§6)**. Only a provider that is approved and has all the required destinations is started or connected, at the start of the Service and when approved or saved. There is no API that rewrites the start command.
- **Default**: the API of the screen (127.0.0.1 only; it cannot be called from the LAN, the remote entrance or MCP): `GET /api/providers` (the list, with `issues`), `POST /api/providers/rescan` (only searches for the files again; it returns new names in `found_new`), `POST /api/providers/{name}/approve` (`{fingerprint, human_confirmed: true}`; if the fingerprint shown on the screen differs from the present one it is 409 `PROVIDER_FINGERPRINT_STALE`), `POST /api/providers/{name}/settings` (`{values}`; a mistake in validation is 400 `PROVIDER_PARAM_INVALID` with `details.param`; before approval it is 409 `PROVIDER_NOT_APPROVED`; it connects again after saving), `POST /api/providers/{name}/install|start|stop|doctor` (§10.1; `install` and `start` need `{human_confirmed: true}`; before approval it is 409 `PROVIDER_NOT_APPROVED`, if `install` is not declared 409 `PROVIDER_NO_INSTALL`, and a `start` whose preparation is not done is 409 `PROVIDER_NOT_PREPARED`), and `POST /api/providers/{name}/check` (a check of the connection: if connected, it takes `ping` and `spec` again over that connection, and if not it opens one temporarily and closes it; the result is `last_check`). Each item of the list: `approval`, `fingerprint`, `launch` {`mode`: spawn|attach, `command`|`endpoint`}, `prepared` (if `install` is declared, whether the preparation is done with the approved declaration; `null` if it is not), `install` (the record of the last preparation: the sha256 of the declaration, the time, and for each step `kind`/`ok`/`detail`), `plan` {`install` (the facts of each step; for `venv` the names, versions, sha256, `size_bytes` and the index of what is fetched), `auto_start` {`command`, `wait_s`}} (`null` if neither `launch` nor `install` is declared), `spec` (a summary of the declaration it has ever connected with), `params`, `values`, `missing_params`, and `connection` {`state`, `since`, `last_rx_at`, `reason`, `needs_human`, `retryable`, `instance`, `clock_skew_s`, `layers`}. A field that cannot be taken is left out (not filled with null).
- **Default** (connection management): each provider has a thread of its own that holds its state (§6). The wait between repeated failures starts at 1 second and doubles up to 60 seconds. A spawn becomes `FAILED` after 5 failures to start in a row (it does not go on by itself), and an attach waits without limit (so that it picks up a resident program started later). While READY it sends `ping` every 10 seconds, and when two in a row are not answered it takes the connection as cut and connects again. (It sends none, and counts none, while a long read is being waited for: §4.1.) When QRP itself closes a connection (unanswered `ping`s, connecting again, a stop), a call still in flight is told `closed by QuantsDig: <reason>`, not that the provider closed the connection (EOF). A reason that needs a person's action (`needs_human`) keeps being retried until the settings or the approval change, or at the upper limit of the wait. A mismatch of versions (the specification's version `PROTOCOL_MISMATCH`, the provider's version `VERSION_MISMATCH`) and a lack of a required field of `spec` are not retried until the settings change.
- Dependencies (each company's SDK) are put into a place of their own for each provider by QRP, **after approval**, only those written in `install` of the declaration file (§10.1) (nothing is put in for a provider that is not approved. QRP does not quietly install at start). A provider that does not write `install` (such as kabu, which the user makes and runs by themselves) is installed by the user as before. **It is not assumed that SDKs and gateways are distributed with this specification** (SDKs are not bundled, and are fetched on the user's PC).

## 11. State of the implementation

Not yet translated. Read §11 of [provider.md](provider.md).

## 12. The conformance check (`mock` is the counterpart)

For each version of the specification there is the same set of checks. A provider that is not built in (QRP's standard ones and the users') can check by itself that it passes.

- **`mock`**: a deterministic mock provider. It declares the time and the rules of fills (a market order at the open is filled at the price of the next open, for example) in `spec`, and reproduces scenarios (a fill, a partial fill, a rejection, an expiry, a disconnection, a reconnection, a change of `epoch`, a duplicate notice, and `UNKNOWN` after a timed-out send). It also serves as **a sample of how to build one**.
- The items of the check (0.1):
  1. `hello`: when the ranges of versions overlap it returns the largest common MINOR. If they do not overlap, `PROTOCOL_MISMATCH`.
  2. `spec`: the required fields, the three values of `access`, `order_types` as an open list, and the form of `cutoffs`.
  3. Idempotency: even if `orders.place` of the same `client_id` is sent twice, there is one order (`idempotency: none` can be checked in the list).
  4. Stage: on a connection of `stage` 0 or 1, `orders.place` is `READ_ONLY_STAGE`.
  5. Fills: `fills.list` returns the same thing however many times it returns the same `fill_id`. `cursor` is opaque.
  6. Timeout: after an order whose response is not returned, the state can be checked with `orders.list`.
  7. Disconnection: it ends at EOF of standard input. `ping` returns.
  8. Notices: `seq` is monotonic within an `epoch`. `epoch` changes on reconnection. Duplicates can be removed by `fill_id`.
  9. The form of values: amounts, quantities and prices are decimal strings. Times are UTC RFC 3339.
  10. Nothing but messages on standard output, and no secret or market value on standard error.
  11. History (0.2): each element of `datasets` has `id`, `shape` and `granularity`, and a `bar` has `sides`. The rows of `market.history` have `t` ascending within the period asked for, each side is four decimal strings, a period wider than the width continues with `next_from`, and `from >= to` is `INVALID_PARAMS` (the rows are checked only for `mock`. No request is sent to a real source).
  12. Data (0.4): each element of `data.datasets` has `id` and `shape`, and a `series` has `entity.kind`, `period.kind` (`date` or `time`) and `fields` (`name`s that do not overlap, and `type`). The rows of `data.read` have only `entity`, a `period` of the declared kind and the declared `fields`, and `decimal` and `integer` are decimal strings. An answer with `complete` false has `next_cursor`, and following it ends. Asking with the `next_cursor` after everything has been returned gives empty rows. Rows asked by period are in ascending `period` within the period. A dataset not declared is `NOT_SUPPORTED` (the rows are checked only for `mock`).
  13. Publication delays and corrections (0.4, **`mock` only**; it is not imposed on third-party providers): the fake catch `mock.catch.d1` is taken in day by day, advancing the source's "now" with `x-mock.catch_at`, and how it looks at each time when the rule of when it can be read ([data.md](data.md) 4.23) is applied matches a table written by hand (a late-published row, a correction, two rows of the same time, a row whose receipt was late, a later correction). The promises on the source's side (`published_at` is not later than the time the answer is returned, it is not put on a row it is not known for, rows are in the order of publication with `cursor`, and `fetched_at` and `usable_from` are not put) are also checked against the answers of `mock`.
- The runner of the check is [examples/provider-mock/conformance.py](../../examples/provider-mock/conformance.py) (`--mock` adds the checks of fills, timeouts and notices. It includes writes, so do not use it on a real account. `--readonly` is for a read-only provider, and it never sends `orders.place` or `orders.cancel`: it does not run the checks 3, 5, 6 and 8, which send orders, and it replaces 4 with a check that `spec` does not declare an order feature. 2026-12-05). The specification, the runner and `mock` are handed out **together in the same version**. JSON Schema is [not implemented].
- **The line of the conformance check** (**default**, 2026-12-26, former Issue 1838): the check does not fail a source that QuantsDig itself connects to. (1) The range of versions the check sends at `hello` is the same as QuantsDig's own range (`SUPPORTED` in `crates/qrp-provider/src/session.rs`, 0.1 to 0.2) (`PROTOCOL_MIN` and `PROTOCOL_MAX` of the runner; if the two places drift apart, `crates/qrp-cli/tests/kit_tools.rs` fails). A source that speaks only 0.2 passes with 0.2, and the answer of `hello` must be the smaller of "the largest the check sent" and `spec.protocol.max`. The `data.*` of 0.4 are read without raising the version (§3.4), so the checks after it also talk in the same range. (2) The fields of accounts and orders are checked **only for the features declared** ("do not write a feature you do not have", §3.1). A source for daily data only or streaming only is not called for `account.balance` or `account.positions` if it does not declare them, and `rules.ruleset` is named only by a source that declares `orders.place`. What was not run is shown in the output as "not applicable" (`対象なし`). (3) With `--readonly`, the fetched rows and cursors of `market.history` and `data.read` are not run (because that would send requests to the real source; they are run only against the `--mock` counterpart). A check that only confirmed the form of the declaration is shown as `PART`, not `PASS`, and the end shows "but the checks against real data were not run: numbers" (`ただし実データの検査は未実行: 番号`). It is not a failure, and the exit code is not changed (it stays 0), but do not read it as "everything passed". Out of scope: that QuantsDig makes `kind` (`external`) and `execution` required (waiting for a policy; the runner looks at these two as before).

## 13. Change history

Not yet translated. Read §13 of [provider.md](provider.md).
