<!-- i18n: source=README.md sha256=e6637ddfe34e -->
English edition of [README.md](README.md) (the Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when it changed after this text was written). The checking tool prints Japanese by default; add `--lang en` to get English lines. `provider.py` has its comments in Japanese, and the test file named below is in the main source tree and not in the kit.

# A sample of a provider that hands over synthetic daily bars as a series (read-only)

A sample that hands daily bars (open, high, low, close, volume and adjustment factor) of **imaginary symbol codes and imaginary values** to QuantsDig as a series of Provider Spec (the declaration of `data.datasets` and `data.read`, specification §3.4 and §4.8). It is built the same way as the [series sample](../provider-series/README.en.md); the only difference is that what it hands over is "daily bars". They are not real symbols and not real data.

One row (symbol code, day, values) corresponds to one row of `equities/bars/daily` of J-Quants. The J-Quants path of QuantsDig (built in) is not changed. This sample exists to confirm that daily bars of the same shape can be handed over from the side of a provider, and that the rows handed over can be read with the same values as the built-in path (where they differ, the differences are counted by kind).

## Files

- `provider.py`: the provider itself (standard library only, Python 3.9 or later). It returns the 16 rows of `bars.json` in the order in which the source published them.
- `bars.json`: a fixed input. 16 rows (r1 to r16). `published_jst` is the time (JST) at which the source published the row, and `null` is a row that does not say its publication time. A field whose value is `null` is not said by the source (it is not filled with 0 or the previous value; it is left out of the row when handed over).
- `provider.json`: the declaration you put in QuantsDig (change the `<…>` in `command` to absolute paths).

## The story of the input (on the side of the source)

| Row | Symbol | Day | What it says | Published (JST) |
| --- | --- | --- | --- | --- |
| r1 | ZZ010 | 02-27 | has values | not said (the past) |
| r2 | ZZ010 | 03-02 | has values | 03-02 17:00 |
| r3 | ZZ020 | 03-02 | has values | 03-02 17:00 |
| r4 | ZZ030 | 03-02 | **does not say prices and volume** (only the adjustment factor) | 03-02 17:00 |
| r5 | ZZ010 | 03-03 | close 104.5 | 03-03 17:00 |
| r6 | ZZ030 | 03-03 | has values | 03-03 17:00 |
| r7 | ZZ020 | 03-03 | has values | **03-04 10:00 (late, by a day)** |
| r8 | ZZ010 | 03-04 | adjustment factor 0.5 | 03-04 17:00 |
| r9 | ZZ020 | 03-04 | has values | 03-04 17:00 |
| r10 | ZZ030 | 03-04 | has values | 03-04 17:00 |
| r11 | ZZ010 | 03-03 | **a correction of r5** (close 104.7) | 03-05 16:00 |
| r12 | ZZ010 | 03-05 | has values | 03-05 17:00 |
| r13 | ZZ020 | 03-02 | the same values as r3, said again | 03-06 09:00 |
| r14 | ZZ030 | 03-05 | **says only the volume** (no prices, no adjustment factor) | 03-07 10:00 |
| r15 | ZZ030 | 03-03 | **a correction of r6** (volume 850; the rest the same) | 03-07 11:00 |
| r16 | ZZ020 | 03-04 | **a correction of r9** (adjustment factor 0.5; the rest the same) | 03-07 12:00 |

The 16 rows say 12 (symbol, day) pairs. Ingestion is set as once at 03-02 09:00 (the past) and once at 17:30 JST on each day from 03-02 to 03-07 (7 times in all).

The symbol codes (ZZ010, ZZ020 and ZZ030) are made in a form that does not overlap the code of any real company. A securities code has a digit as its first character, letters are used only at the 2nd and 4th places, and the letters used are limited (Japan Exchange Group, "Alphanumeric securities codes", https://www.jpx.co.jp/sicc/code-pr/index.html, checked in 2026-12; the page is in Japanese). A code that starts with a letter is not made under this allocation rule.

## Check it

```
python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-synth-bars/provider.py
```

The test `crates/qrp-cli/src/provider_data/daily_bars_test.rs` of the main body (a test in the main source tree; it is not in the kit) takes in the same 16 rows by two paths and compares them.

- The provider path: it actually starts the provider, takes in with `data.read`, and reads the declared relation with `series_rows` (how it looks at a given time).
- The built-in path: it puts the same rows, turned into the form after reading (`DailyRecord`), into `Ingest::stage_daily` (the step that reads a J-Quants response is not passed), and reads them with `daily_market` and `daily_adjustment`.

### The expected numbers (by kind)

What is compared is the value that the two paths show for each (symbol, day). The kinds are as follows.
`equal` = prices, volume and adjustment factor are all the same; `both_without_prices` = a day without prices, where both show only the adjustment factor; `only_old` = only the built-in path shows a row; `only_sdk` = only the provider path shows a row; `different` = the values differ.

| What is compared | equal | both_without_prices | only_old | different | only_sdk |
| --- | --- | --- | --- | --- | --- |
| How it looks at 03-05 15:00, and the built-in (r1 to r10) | 8 | 1 | 1 | 0 | 0 |
| How it looks at 03-05 18:00, and the built-in (r1 to r12; r11 replaces r5) | 9 | 1 | 1 | 0 | 0 |
| How it looks at 03-07 00:00 (after r13), and the same built-in | 9 | 1 | 1 | 0 | 0 |
| How it looks at 03-03 18:00, and the last form of the built-in (after r1 to r12 are taken in; the difference from a path that has no time) | 3 | 1 | 6 | 1 | 0 |
| How it looks at 03-08 00:00 (after r14 to r16), and the built-in (r1 to r13; r14 to r16 not yet taken in) | 7 | 1 | 1 | 2 | 1 |
| How it looks at 03-08 00:00, and the built-in (after r14 to r16 are also taken in) | 9 | 1 | 1 | 0 | 1 |

- The 1 `only_old` in the 5 rows other than the 03-03 18:00 one is r1. The built-in path has no publication time, so it shows r1; the provider path does not read a row of the past that has no publication time at any time.
- The 6 `only_old` in the last row are the rows that had not yet been said at that time (r1, r7, r8, r9, r10 and r12), and the 1 `different` is r5 (the close 104.5 before the correction, and 104.7 in the last form of the built-in). This is not a mistake of either path; it shows that the built-in path has no time.
- The 1 `only_sdk` in the two 03-08 00:00 rows is r14. The built-in path has no place to put the volume of a day on which the four prices are not complete (it shows only the adjustment factor on that day if there is one), and r14 does not say an adjustment factor either, so it shows nothing (a day like this is a made-up scene, and it is not said to be in a real response). The provider path shows the volume that was said as it is. The 2 `different` are the difference while the built-in path has not yet taken in r15 (volume of r6 800 to 850) and r16 (adjustment factor of r9 1 to 0.5). After they are taken in, both become `equal`.
- Number of ingestions and rows: 7 times, and the rows added are 1, 3, 2, 4, 2, 0 and 3 (15 in all; r1 counts 1 as `held` = not read because it has "no publication time", and r13 counts 1 as `same` = not added because it is "the same value said again").
- The provider path reads a row from the later of the time it was said and the time of ingestion. The correction r11 (said at 16:00, taken in at the 17:30 round) is 104.5 until 03-05 17:29 and 104.7 from 17:30. The late r7 (said at 03-04 10:00, taken in at the 17:30 round) is read from 03-04 17:30.
- Even when Service is stopped and started again **between rounds** of ingestion (the progress is saved and read back, and the provider is started again too), the number of rows of each round (added, same, not read) is the same as when it is not stopped, and how all 3 symbols look at every time at 30-minute steps from 03-02 00:00 to 03-07 23:30 is the same as when it is not stopped. A stop in the middle of one ingestion is not looked at in this test (`story_restart_test.rs` treats separately the case where the progress did not remain).

## The division (what the SDK alone can do, and what needs the main body)

What the SDK (the provider side) alone can do: the declaration of symbols, days and values; handing over rows with `data.read`; declaring the origin (`source_ref`) and the publication time (`published_at`); handing over corrections and restatements as new rows; leaving out of the row the field of a day without prices; the conformance check (`conformance.py` above).

What needs the main body (this sample does not touch it): how the time from which a row may be read is decided (the declaration `publication.availability`, and `fetched_at` and `usable_from`, which the main body attaches; data.md 4.23); the engine reading daily bars from the relation of the core (there is no entrance that reads a declared relation as prices); applying the adjustment factor (the main body does it when reading); where the trading calendar and the class of a symbol (a character field) are kept.
