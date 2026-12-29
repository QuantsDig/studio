<!-- i18n: source=README.md sha256=034cfe42b18b -->
English edition of [README.md](README.md) (the Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when it changed after this text was written). `mock_provider.py` has its comments in Japanese. The checking tools print Japanese by default; add `--lang en` to get English lines (the order of the lines and the exit code are the same).

# A sample of Provider Spec 0.2: `mock` and the conformance check

A model for someone who has read [docs/spec/provider.en.md](../../docs/spec/provider.en.md) (English; the parts not yet translated are in [provider.md](../../docs/spec/provider.md)) and builds their own provider (a child process that connects to a broker or a market-data vendor).

- `mock_provider.py`: a deterministic mock provider. It uses only the Python standard library, no external SDK and no network (**the language is not specified by the specification**: any language will do if it can speak one JSON per line over standard input and output). Its comments are in Japanese, and an example of the start command and of `hello` are at the top.
- The mock catch `mock.catch.d1` (`CATCH_STORY` in `mock_provider.py`): a story of the daily catch of an imaginary port, with late publication, a correction, two rows at the same time and a restatement. When you move the source's "now" with `x-mock.catch_at`, `data.read` returns only the rows published by that time. Item 13 of `conformance.py --mock` compares how "the time a row can be read" looks with the daily intake against a hand-written table (it is not applied to a third-party provider).
- Synthetic market data (for testing how ticks are handed over): it takes `market.quote` and `market.ticks` with `subscribe` and sends them with `x-mock.tick` (see "Synthetic market data" below). **The shape of these notifications is the "provisional form" of §7 of provider.md (2026-11-25 and 12-15; not yet made a promise of a version)**, and the mock only copies it as it is. The shape may change.
- `conformance.py`: the runner of the conformance check. It starts the provider to be checked as a child process and tries it with JSON over standard input and output only. It does not depend on the language of the provider.

## Run it

Python 3.9 or later is needed (standard library only).

```
python3 examples/provider-mock/mock_provider.py          # try by hand (paste one JSON per line into standard input)
python3 examples/provider-mock/conformance.py --mock -- python3 examples/provider-mock/mock_provider.py
```

To check your own provider, leave out `--mock` and write the start command after `--`. A provider that only reads adds `--readonly` (it never sends `orders.place` or `orders.cancel`; the template is [../provider-template/](../provider-template/README.en.md)). The checks of fills, timeouts and notifications can be used only with an implementation that speaks `x-mock.advance` and `x-mock.scenario` (extensions that start with `x-`). **Do not use them with a provider that connects to a real account** (they include checks that write).

## Try by hand

```
{"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.1"}, "client": {"name": "me", "version": "0"}, "stage": 2}}
{"id": 2, "method": "spec", "params": {}}
{"id": 3, "method": "orders.place", "params": {"client_id": "c1", "instrument": {"market": "JP", "symbol": "1301"}, "side": "BUY", "quantity": "100", "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"}, "decision_day": "2026-01-05"}}
{"id": 4, "method": "x-mock.advance", "params": {}}
{"id": 5, "method": "fills.list", "params": {}}
```

## Synthetic market data (`market.quote`, `market.ticks`)

All the values are synthetic and are not a real market. No key and no network are needed. The `data` of a notification carries `"x-synthetic": true`, and `x-synthetic` is also written in `markets.FX["market.subscribe"]` of `spec`.

```
{"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.1"}, "client": {"name": "me", "version": "0"}, "stage": 1}}
{"id": 2, "method": "subscribe", "params": {"topics": [{"topic": "market.quote", "keys": ["USD_JPY"]}, {"topic": "market.ticks", "keys": ["USD_JPY"]}]}}
{"id": 3, "method": "x-mock.tick", "params": {"count": 2}}
```

- Subscription: the keys are the currency pairs `USD_JPY` and `EUR_USD` (both if you name none). If `stage` is 0 it is `READ_ONLY_STAGE`, and an unknown key or topic is `denied`. `granted` in the answer has the shape `{"topic", "keys"}` (`orders` and the like are still only names).
- Sending: the mock has no clock and does not send by itself. With `x-mock.tick` (`{"count": 1 to 50}`, default 1), for each subscribed currency pair, one `market.quote` (`{symbol, bid, ask, t}`) and one `market.ticks` (`{symbol, price, side, size, t}`) per step are sent, one line each, only for what was subscribed. `price`, `bid` and `ask` are decimal strings, `side` is the side that took, and `t` is UTC down to milliseconds.
- The same sequence: the values and `t` are decided only by the seed, the currency pair and the number of the step (integer arithmetic, the same on every machine). `x-mock.tick_seed` (`{"seed": an integer of 0 or more}`, default 1) sets the seed and returns the step number to 0. From the same seed the same sequence comes out from the start. `t` goes forward by 250 ms from a fixed origin (2026-01-05T00:00:00Z).
- A test of gaps (provider.md §7): `skip_seq` of `x-mock.scenario` (skips one `seq` of the next notification = a dropped notification) and `new_epoch` (`epoch` changes and `seq` returns to 1). The receiver treats the topic as having a gap by a hole in `seq` or a change of `epoch`.
- **The check of this mock's notifications is not in the conformance check (`conformance.py`).** Whether to add a check of notifications (subscription, `epoch`, `seq`, flushing line by line) to the conformance check is a question of the specification, and will be decided separately.

## State

A sample for as long as Provider Spec is 0.x (Draft). In 0.2 we added the declaration of what can be taken as history (`datasets`) and the mock's 1-minute bars (`market.history`). It also speaks the declaration of data that belongs to no market of 0.4 (`data.datasets`) and a mock daily series (`data.read`, `mock.series.d1`) (the values are synthetic values decided only by the key and the date). When the specification changes, this is changed with it. The QRP itself does not yet have a client for this specification (docs/spec/provider.md §11).

**Why `spec.data` of 0.4 is declared although `protocol` is in the range 0.1 to 0.2**: the range of versions QRP speaks at `hello` is now up to 0.2, but it reads `spec.data` **whatever the number of the version** ([provider.md](../../docs/spec/provider.md) §11). So even if `mock` keeps the maximum of `protocol` at 0.2 and declares `data`, QRP can list and read it. Conversely, an old provider that has no `spec.data` gets an empty list, and QRP does not send it `data.read`. A provider that does not use `data` need not declare anything.

## When a mistake is made on purpose (`mistakes_provider.py`)

`mistakes_provider.py` is a provider for tests that only declares one series, and breaks the declaration or the answer in one place by the environment variable `MISTAKE=<name>` (it is not in the kit). The same [table](../../crates/qrp-cli/tests/golden/provider_mistakes.json) is read by the test that runs the mistakes through the real functions of QuantsDig (`crates/qrp-cli/src/provider_data/mistakes_test.rs`) and by the test that runs them through the checks of this kit (`service_verdicts_test.py`). The checks fail **only what QuantsDig does not use or refuses**. What QuantsDig takes in (the freedom of how `unit`, `rate_limit`, `period.frequency` and `description` are written) is not failed.

| Name | Mistake | QuantsDig | Check 12 of `conformance.py --readonly` | `pit_check.py` |
|---|---|---|---|---|
| `noaccess` | `access` is not written | not used: `ACCESS_NOT_GRANTED` | fails it | does not fail it |
| `upper` | a field name with an upper-case letter (`Open`) | not used: `NAME_NOT_USED` | fails it | fails it (C0) |
| `float` | a field type of `float` | not used: `FIELD_TYPE_NOT_USED` | fails it | fails it (C0) |
| `entitykind` | `entity.kind` of `equity` | not used: `ENTITY_NOT_USED` | fails it | fails it (C0) |
| `avail` | `publication.availability` of `daily` | not used: `AVAILABILITY_NOT_USED` | fails it | fails it (C0) |
| `unit` | `unit` is free text (`yen!!`) | takes it in | does not fail it | does not fail it |
| `noid` | the dataset has no `id` | not counted as a dataset (`404 DATASET_NOT_FOUND`) | fails it | cannot start (exit code 3) |
| `idupper` | the dataset `id` has upper-case letters (`Bars.D1`) | not used: `NAME_NOT_USED` | fails it | fails it (C0) |
| `norate` | `rate_limit` is not written | takes it in | does not fail it | does not fail it |
| `freq` | `period.frequency` is free text (`daily`) | takes it in | does not fail it | does not fail it |
| `dupfield` | two field names are the same | not used: `NAME_NOT_USED` | fails it | fails it (C0) |
| `fieldcol` | a field name is `period` (a column QuantsDig adds) | not used: `NAME_NOT_USED` | fails it | fails it (C0) |
| `nodescr` | a field has no `description` | takes it in | does not fail it | does not fail it |
| `terms` | `terms.storable` is `UNKNOWN` | refuses to take it in: `TERMS_NOT_STORABLE` | does not fail it | a note (C0; not a failure) |
| `numvalue` | a `decimal` value is passed as a JSON number | refuses the batch that holds the answer (`502 PROVIDER_BAD_ANSWER`) | does not fail it | fails it (C0) |
| `badperiod` | a `period` of `2026/03/02` | refuses the batch that holds the answer (`502 PROVIDER_BAD_ANSWER`) | does not fail it | fails it (C0) |
| `badpub` | a `published_at` of `2026-03-02 17:00` | refuses the batch that holds the answer (`502 PROVIDER_BAD_ANSWER`) | does not fail it | fails it (C0) |
| `undeclared` | a row has a field that is not declared | refuses the batch that holds the answer (`502 PROVIDER_BAD_ANSWER`) | does not fail it | fails it (C0) |
| `nullfield` | a value is `null` | takes it in | does not fail it | does not fail it |
| `ignoreperiod` | `period_from` and `period_to` are not looked at, and rows outside the period are returned too | takes it in when no period is asked; refuses when a period is asked (`502 PROVIDER_BAD_ANSWER`) | does not fail it | a note (C0; not a failure) |

- `conformance.py` reads rows only with a `--mock` peer, so the mistakes of the rows (from `numvalue`) are not seen with `--readonly` (the `PART` line says so). `pit_check.py` C0 sees the mistakes of the rows.
- `conformance.py` fails `noid` (a dataset with no `id`) because the specification (§3.4) makes `id` required; QuantsDig simply ignores such an item. `noaccess`, `avail`, `upper`, `idupper` and `dupfield` are also failed first by the checks of the specification. `float`, `entitykind`, `fieldcol` and the mistakes of the rows are failed by the checks added for what QuantsDig refuses.
- Of the ones the kit does not fail, `terms` and `ignoreperiod` are cases where QuantsDig refuses, so `pit_check.py` says so as a note of C0.
