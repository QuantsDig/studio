<!-- i18n: source=README.md sha256=ab31d4e435ae -->
English edition of [README.md](README.md) (the Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when it changed after this text was written). The checking tools print Japanese by default; add `--lang en` to get English lines (the order of the lines and the exit code are the same). Some files this text points to are in Japanese: `provider.py` (comments), `story.json`, and the documents of the main source tree (`docs/spec/data.md`, `qql.md`, `dsl.md`, `runtime.md`), which are not translated yet.

# A sample of a provider that hands over a series (read-only)

A sample of a provider that hands QuantsDig a **series** of a shape you decide (a sequence of key, date and value, for example the daily catch, the number of visitors to a shop, or a price index). To the skeleton of the [template](../provider-template/README.en.md) it adds only one declaration of `spec.data` and `data.read`. The account and order parts are those of the template, and it accepts no order. The whole way of building a provider is in [docs/provider-guide/README.en.md](../../docs/provider-guide/README.en.md).

The values it hands over are the **daily catch of an imaginary port** (not a real port, not real data). It contains four situations that happen on the side of the source.

- Publication is late (the value of an observed day is published the next day)
- A correction (a published value is corrected later)
- The same value is said again (a row that says nothing new)
- Some rows of the past have an unknown publication time (the time is not guessed and filled in)

## Files

- `provider.py`: the provider itself. The 10 lines of `SOURCE` are the story on the side of the source; to make your own series, replace them with code that calls the API of your source.
- `provider.json`: the declaration you put in QuantsDig (the same as the template; change the `<…>` in `command` to absolute paths). Its name is `my_series_provider`: `_` and not `-`, because a `-` in the name of the place the rows are taken into cannot be written in `import alt` of a Strategy. What to make the same when you copy it and give it your own name is in the guide ([README.md](../../docs/provider-guide/README.md) section 3). If the name has a `-`, `pit_check.py` says so at the end of its output (the verdict and the exit code do not change).
- `story.json`: a hand-written table of expected values. The values that can be seen at each time, and the judgement decided from those values. It is the same story and the same values as the QuantsDig test (`crates/qrp-qql/tests/series_pit_table.rs` in the main source tree; it is not in the kit).
- `story_check.py`: a small check that takes in `provider.py` day by day, shows how it looks under the rule of the time from which a value can be read ([docs/spec/data.md](../../docs/spec/data.md) 4.23 in the main source tree; it is not in the kit), and compares it with `story.json`. It is a copy of how QuantsDig itself reads, and not a tool for confirming that your provider keeps the rule. It is a thing for reading the rule and comparing it with your own implementation.

## Check it

```
python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-series/provider.py
python3 examples/provider-series/story_check.py
```

On Windows, read `python3` in this guide as `python` or `py -3` (`python3` can be the entrance to the Microsoft Store and may not work). On a Windows with several Pythons, `py -3` is not always the newest (it may point to an old one and stop with "3.9 or later is needed"). Look at the list with `py -0` and name the version, for example `py -3.14`.

The first checks the shape of the exchange (including the shape of the declaration). The check that actually takes a series (12) sends a request to the real source, so it is not applied to a third-party provider (only to the `--mock` mock). The second prints `全部合格` ("all passed"; with `--lang en`, `all passed`) when the values and judgements seen in this story match the table. `--mutate 1` to `3` (a reader with one rule broken) print that they differ from the table.

## Check that your provider does not mix in future information (`pit_check.py`)

`story_check.py` is a copy of how QuantsDig reads, and not a tool that checks your provider. `pit_check.py` is the opposite: it checks **the rows the provider returns** from the outside, with standard input and output only (Python standard library only; QuantsDig itself, Rust and real data are not needed). It looks at the following properties, which do not depend on how rows are read.

| | Property | If it is broken |
|---|---|---|
| C0 | The declaration is in a form QuantsDig uses, and the form of the answers read is accepted by QuantsDig (it fails only what QuantsDig does not use or refuses; a `terms.storable` that cannot be taken in, and an implementation that returns rows outside the period, are said as notes, not failures) | QuantsDig does not use the dataset (`FIELD_TYPE_NOT_USED` and the like), or refuses the batch of an intake that holds the answer (`502 PROVIDER_BAD_ANSWER`). [Guide](../../docs/provider-guide/README.en.md) |
| C1 | The publication time of every row is not later than the time of the call (the source's "now") | A later publication is returned in advance |
| C2 | Even if you change `period_from` and `period_to`, the rows of the same observation do not change | The value changes with the range asked for, for example by dividing by the maximum of the whole period or filling an earlier value with a later one |
| C3 | Even if you narrow `entities`, the rows of the keys that remain do not change | Standardization or ranking across keys uses a key that was not asked for |
| C4 | Even if you advance the source's "now", rows seen before do not disappear or change, and the publication time of a newly appeared row is later than the previous "now" | A correction is rewritten in place instead of being a new row, or a row that should have been already published is added afterwards |
| C5 | What follows the cursor is only the rows added in the meantime. The rows asked for by period are the part of the rows that the cursor can take, and the latest value of the same observation is the same | Later information is in only one of the cursor path and the period path |
| C6 | (A caution only; it does not decide pass or fail) The publication times are all the same distance from the start of the observed period, or are before the period starts | A suspicion that the publication time was guessed and filled in (§4.8 decides that an unknown publication time is not filled in) |

```
python3 examples/provider-series/pit_check.py                 # check this sample at the times of the story
python3 examples/provider-series/pit_check.py --self-test     # break the sample on purpose, and see that the checker does not miss it
python3 examples/provider-series/pit_check.py --dry-run --provider "python3 mine/provider.py" --now-env MY_SOURCE_NOW --now 2026-03-02T00:00:00Z --now 2026-03-05T00:00:00Z
```

The output of the checking tools (`conformance.py`, `story_check.py` and `pit_check.py`) is UTF-8. What goes to the screen can be read as it is. **When you write it to a file**: in PowerShell 5.1, first run `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` and then run the tool (if you do not, the Japanese text is garbled). `>` of cmd is fine as it is (it writes UTF-8 bytes).

This sample itself has one key, so C3 is unchecked, and it ends with **exit code 2** (the last line `結果: 失敗なし。ただし未検査 1 件…`, "result: no failure, but 1 untested…"; with `--lang en`, `result: no failure. But untested: 1 …`). It is not a failure.

For your own provider, add `--provider "start command"`. If there is an entrance that decides the source's "now" with an environment variable (the section above), add `--now-env NAME` and two or more `--now` (UTC, RFC 3339) in time order, and C1 to C5 are all checked. If there is no such entrance, only C1, C2, C3 and part of C5 are checked with the real clock, and C4 is checked only when you add `--live-wait seconds` (two reads with time between them).

For a path with spaces, Japanese letters or quotation marks, make the whole command one string and put quotation marks around the paths inside (the same goes for the path of `python3` / `python` when this kit itself is placed where the path has spaces). An example for macOS and Linux (the path with spaces is put in `'…'`):

```
python3 examples/provider-series/pit_check.py --provider "python3 '/home/me/my provider/provider.py'"
```

An example for PowerShell:

```
python .\pit_check.py --provider '"C:\Program Files\My Provider\provider.exe" --readonly' --now-env MY_SOURCE_NOW --now 2026-03-02T00:00:00Z --now 2026-03-05T00:00:00Z --provider-json "C:\Program Files\My Provider\provider.json"
```

`period_from`, `period_to` and `entities` are optional arguments (provider.md 4.8). A provider that does not look at them returns rows outside the range asked for, so C2 and C3 are shown as "not checked" and not as failures.

**Number of calls and the interval**: it calls `data.read` many times, changing how it asks. Before running, it prints "at least and at most about how many times" (`--dry-run` only prints and does not call), and with `--max-calls` (default 100; it stops when exceeded) and `--interval` seconds (the gap between calls) you fit it to the API limit or the cost of the source. A source with many pages may exceed the estimate.

**Environment variables**: the provider gets an empty environment with only `PATH` (and `SystemRoot` on Windows), the variables written in `env_pass` of `--provider-json`, and the variables named with `--env-pass NAME` (the same form as when QuantsDig itself starts a provider). The values are not shown; only the names are printed.

**No row values in the output**: what it prints is only the name of the check, the number of rows, the key (`entity`), the observed period (`period`), times, and the property that failed. Even if you paste the output, the data of the source (the values of `fields`) is not in it.

**The edges of the period**: `period_from <= period < period_to` cuts by the **observed period (`period`)** (provider.md 4.8). It does not cut by the publication time (`published_at`). C2 changes the edges of the observed period at several places and checks that the rows of the same observation (key, `period`, value and `published_at`) agree with the same range of the answer asked for over the whole period.

**What is printed at the end and the exit code** ("all passed" and "has unchecked" are different. Note that when the file `pit_check.py` is not found, Python itself ends with exit code 2. Do not go by the code alone: tell them apart by **whether the last line that starts with `結果:` (`result:` with `--lang en`) is printed**. If it is not printed, the check did not run):

| Exit code | What is printed at the end | Meaning |
|---|---|---|
| 0 | `結果: 全部合格…` (`result: all passed …`) | All the properties looked at passed, and nothing is unchecked |
| 2 | `結果: 失敗なし。ただし未検査 n 件…` (`result: no failure. But untested: n …`) | There is no failure, but there are properties not checked because there was no entrance (not a failure. You cannot say "it does not look at future information"). With `--strict` it becomes 1 |
| 1 | `結果: 失敗 n 件…` (`result: n failed …`) | A property was broken |
| 3 | (the reason on standard error) | The check could not start, or it stopped at the upper limit of calls |

Even a pass is not a proof that there is no look-ahead. It is the range of these six properties. Checking that an expression has no look-ahead is another layer.

**"Can it be used in past trials", printed before the `結果:` line**, is a **separate statement of fact** from the verdict above (the verdict and the exit code do not change). "No failure" means that no suspicion of looking ahead was found; it does not mean that the rows can be read in a past trial. It prints the number of rows with and without a publication time in the last answer that read the whole period. A row with no publication time, taken in as past data, is stored but does not show up in a read at a given point in time (`as_of` in QQL, `import alt` in a Strategy). Rows you go on taking after the intake has once reached its end can be read from the time they were taken in (the guide [README.md](../../docs/provider-guide/README.md) section 2, "Passing a file of your own").

**When the provider could not start** (exit code 3), it prints the last few lines of the provider's standard error. A line that may hold a key is not shown (a line with a word such as `password`, `secret`, `api key`, `token`, `Authorization`, `Bearer` or `Cookie` followed by a value-like string [a line with the word alone, such as "token expired", is shown], with a `user:pass@` inside a URL, or with the value of an environment variable you passed with `--env-pass`; for a key-like value of 12 characters or more, its first or last 6 characters alone are enough). Other lines can still hold a secret, so look at the output yourself before you paste it to an AI or into an issue. When a provider that needs an environment variable was run without `--env-pass`, the reason shows here.

## Three points to watch when you add a series

These three are easy to forget, and if you forget them it only looks like "it does not work".

1. **Write `access: "GRANTED"` in the declaration.** A dataset without it is not counted as permitted and is not used (`ACCESS_NOT_GRANTED`). If you also write `rate_limit`, QuantsDig calls at the number of times you wrote (if absent, once a second).
2. **If you return `complete: true` the first time, the past ends there.** QuantsDig treats the rows up to the first answer with `complete: true` as the past, and what follows as the ordinary ingestion. A row of the past can be read from the time it was published (a row without a publication time is not read). A row of the ordinary ingestion can be read from the later of its publication time and the time it was received. When you hand over the history of a source in several pages, keep `complete: false` until the last page.
3. **`publication.availability` is the declaration of from when a published value may be read.** `instant` is from that time; `next_day` (the default when not written) is from the day after publication. The author of the provider decides it, and the guide is how the source actually publishes. A series that is published at any time during the day, with an exact publication time, is `instant`. A series that is published in a batch per day, with times known only to the day, is `next_day`. If unsure, use `next_day` (the side where the time it can be read is later). If you change it afterwards, the values that could be read in the past would change, so a change of the declaration is refused (raise the version of the shape and make it a different series).

## Provide an entrance that decides the source's "now"

The behaviour of a source where publication is late or a value is corrected cannot be reproduced with a real source. This sample decides the source's "now" with the environment variable `STORY_NOW` (UTC, RFC 3339). In your own provider too, if you make one entrance through which a container imitating the API of your source can be given the "now", you can test the delay of publication and corrections the same way at any time. The mock ([provider-mock](../provider-mock/README.en.md)) has an extension method with the same purpose, `x-mock.catch_at`.

This entrance is for tests that start the provider yourself (`story_check.py`). The child process that QuantsDig starts gets only `PATH` (and `SystemRoot` on Windows) and the variables named in `env_pass` of the approved `provider.json`, so `STORY_NOW` is not passed through QuantsDig.

## Limits

- QuantsDig's ingestion has no entrance through which the time of ingestion can be given. `fetched_at` becomes the real now, so the story of March 2026 cannot be reproduced as it is in QuantsDig itself. `story_check.py` of this sample is a small copy of the rule of the time from which a value can be read, and not a run through the main body.
- The entrance that reads an ingested series and the daily ingestion are in the main source tree (2026-12-26). From a query you read with `series_catalog` and `series_rows` of QQL ([docs/spec/qql.md](../../docs/spec/qql.md) §2.13 in the main source tree), and from a Strategy script with `import alt <relation> max_age … as <alias>` ([docs/spec/dsl.md](../../docs/spec/dsl.md) §3 "Series kept apart" in the main source tree). But `import alt` is shut for a while in the distributed version. In a version where `alt-series` appears in `shut` of `GET /api/health`, writing it is refused ([docs/spec/runtime.md](../../docs/spec/runtime.md) §1.11 in the main source tree). The daily automatic ingestion is only for datasets that the person wrote in the file `provider-data-follow` directly under home, and if the file does not exist nothing is taken automatically ([docs/spec/data.md](../../docs/spec/data.md) 4.23 in the main source tree). There is not yet an entrance to turn it on from the screen.
- Ingestion can also be done by hand with `quantsdig provider data` or `POST /api/providers/{name}/data`. On the Windows app, typing just `quantsdig` finds nothing, so call it by its full path (step 6 of the [guide](../../docs/provider-guide/README.en.md)).
