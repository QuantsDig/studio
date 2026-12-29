<!-- i18n: source=README.md sha256=0d832bc5f26e -->
English edition of [README.md](README.md) (the Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when it changed after this text was written). `provider.py` has its comments in Japanese, and the test file named below is in the main source tree and not in the kit.

# A sample of a provider that hands over synthetic daily rates as a series (read-only)

A sample that hands a daily rate (how many yen one dollar is) with **made-up values** to QuantsDig as a series of Provider Spec (the declaration of `data.datasets` and `data.read`, specification §3.4 and §4.8). It is built the same way as the [series sample](../provider-series/README.en.md) and the [synthetic daily bars sample](../provider-synth-bars/README.en.md); the only difference is that what it hands over is "one exchange rate a day". The name of the currency pair is `USD_JPY`, but all the values are made up and are not real rates.

One row (currency pair, day, value) corresponds to one day of the USD/JPY spot rate at 17:00 in Tokyo of the Bank of Japan (`FXERD04`). The Bank of Japan path of QuantsDig (built in) is not changed. This sample exists to confirm that daily rates of the same shape can be handed over from the side of a provider, and that the rows handed over can be read with the same values as the built-in path (where they differ, the differences are counted by kind).

## Files

- `provider.py`: the provider itself (standard library only, Python 3.9 or later). It returns the 8 rows of `rates.json` in the order in which the source published them.
- `rates.json`: a fixed input. 8 rows (q1 to q8). `published_jst` is the time (JST) at which the source published the row, and `null` is a row that does not say its publication time. A day whose `rate` is `null` is a day for which the source says no value (a holiday; it is not filled with 0 or the previous value, and the row is handed over with empty `fields`).
- `provider.json`: the declaration you put in QuantsDig (change the `<…>` in `command` to absolute paths).

## The story of the input (on the side of the source)

| Row | Day | What it says | Published (JST) |
| --- | --- | --- | --- |
| q1 | 02-27 | 150.10 | not said (the past) |
| q2 | 03-02 | 150.25 | 03-04 10:00 (two business days later) |
| q3 | 03-03 | 150.40 | 03-05 10:00 |
| q4 | 03-04 | **says no value** (a holiday) | 03-06 10:00 |
| q5 | 03-05 | 150.60 | **03-09 10:00 (over a weekend)** |
| q6 | 03-03 | **a correction of q3** (150.45) | 03-09 11:00 |
| q7 | 03-02 | the same value as q2, said again | 03-10 09:00 |
| q8 | 03-06 | 150.70 | 03-10 10:00 |

The 8 rows say 6 days. Ingestion is set as once at 03-02 09:00 (the past) and once at 17:30 JST on each business day of 03-02 to 03-06, 03-09 and 03-10 (8 times in all).

## Check it

```
python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-synth-usdjpy/provider.py
```

The test `crates/qrp-cli/src/provider_data/usdjpy_series_test.rs` of the main body (a test in the main source tree; it is not in the kit) takes in the same 8 rows by two paths and compares them.

- The provider path: it actually starts the provider, takes in with `data.read`, and reads the declared relation with `series_rows` (how it looks at a given time).
- The built-in path: for each time of ingestion it makes the form in which the Bank of Japan would answer (for each business day, the value said by that time, or `null` if there is none), stages it with `Ingest::add_boj_usdjpy` and reads it with `fx_usdjpy`.

### The expected numbers (by kind)

What is compared is the value that the two paths show for each day. The kinds are as follows.
`equal` = the same value; `both_without_value` = both show the day as a day with no value; `only_old` = only the built-in path shows a row; `only_sdk` = only the provider path shows a row; `different` = the values differ.

| What is compared | equal | both_without_value | only_old | different | only_sdk |
| --- | --- | --- | --- | --- | --- |
| How it looks at 03-06 18:00, and the built-in (up to the answer of 03-06 17:30) | 2 | 0 | 1 | 0 | 1 |
| How it looks at 03-09 18:00, and the built-in (up to the answer of 03-09 17:30) | 3 | 1 | 1 | 0 | 0 |
| How it looks at 03-11 00:00, and the built-in (up to the answer of 03-10 17:30) | 4 | 1 | 1 | 0 | 0 |
| How it looks at 03-04 18:00, and the last form of the built-in (the difference from a path that has no time) | 1 | 0 | 5 | 0 | 0 |
| How it looks at 03-05 18:00, and the last form of the built-in | 1 | 0 | 4 | 1 | 0 |

- The 1 `only_old` (the first three rows) is q1 (02-27). The built-in path has no publication time, so it shows it; the provider path does not read a row of the past that has no publication time at any time.
- The 1 `only_sdk` of the first row is 03-04 (the holiday). The answer of the Bank of Japan says a day with no value as `null`, and a `null` after the last value may be a day not yet published, so the built-in reading does not stage it (a later ingestion reads it again). At that time no later day has a value yet, so the built-in path does not show 03-04. The provider path shows the said "day with no value" from the time it was said. From the second row on, the value of 03-05 has come, so the built-in path also stages 03-04 as a day with no value (`both_without_value`).
- The last two rows show that the built-in path has no time (it is not a mistake of either path). The 1 `different` of the fifth row is 03-03 (150.40 before the correction, and 150.45 in the last form of the built-in).
- Number of ingestions and rows: 8 times, and the rows added are 1, 0, 0, 1, 1, 1, 2 and 1 (7 in all; q1 counts 1 as `held` = not read because it has "no publication time", and q7 counts 1 as `same` = not added because it is "the same value said again").
- The provider path reads a row from the later of the time it was said and the time of ingestion. The correction q6 (said at 03-09 11:00, taken in at the 17:30 round) is 150.40 until 03-09 17:29 and 150.45 from 17:30.
- Even when Service is stopped and started again **between rounds** of ingestion (the progress is saved and read back, and the provider is started again too), the number of rows of each round is the same as when it is not stopped, and how it looks at every time at 30-minute steps from 03-02 00:00 to 03-10 23:30 is the same as when it is not stopped.

## The division (what the SDK alone can do, and what needs the main body)

What the SDK (the provider side) alone can do: the declaration of the currency pair, the day and the value; handing over rows with `data.read`; declaring the origin (`source_ref`) and the publication time (`published_at`); handing over corrections and restatements as new rows; handing over a day with no value with empty `fields`; the conformance check (`conformance.py` above).

What needs the main body (this sample does not touch it): how the time from which a row may be read is decided (the declaration `publication.availability`, and `fetched_at` and `usable_from`, which the main body attaches; data.md 4.23). The engine reading `fx_usdjpy`, which it uses for conversion, from a declared relation (there is no such entrance; the engine treats "a day with no value" `MISSING_VALUE` and "a day with no row" `MISSING_ROW` apart, so when replacing it the two must be handed over apart). How the engine treats the fact that the Bank of Japan publishes a day about two business days late (`USDJPY_DELAY_SESSIONS` on the engine side).
