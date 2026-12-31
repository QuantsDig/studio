<!-- i18n: source=README.md sha256=fa1ed59f45c7 -->
# Quants Dig Studio

[日本語](README.md) · [User guide (Japanese)](https://quantsdig.com/docs/) · [Windows version](https://quantsdig.com/) · [Build a provider](docs/provider-guide/README.en.md)

Quants Dig Studio (the command is `quantsdig`) lets you backtest trading rules on your own data. Connect your own AI over MCP to test an idea, or write and run a rule directly in your browser. It works on Japanese stocks (daily bars) and FX and crypto assets (minute bars; GMO Coin's BTC, ETH and XRP against the yen). For crypto, starting the recording of market trades (everyone's trades, not your own fills) also gives second bars; this is separate from the regular minute-bar fetch, which takes in only closed bars and so runs a few minutes behind.

For example, if you look at the results of a Japanese-stock backtest stock by stock, you can check whether the gains and losses are concentrated in a few stocks. You can open a trade on the chart to check when it bought and sold.

This repository is the source. You can clone or fork it and build the local version on macOS, Linux or Windows. Its features may differ from the Windows installer version (see the [official site](https://quantsdig.com/) for it).

- License: free. You may use it to verify, research and trade with your own funds (companies may too). You may not provide it for payment or use it for payment on behalf of others. You can fork it with GitHub's fork feature, but you may not redistribute it in any other way. For the exact terms see [LICENSE](LICENSE) (the Japanese text is the original; an English reference translation is [LICENSE.en](LICENSE.en)).
- The specification (the source of truth): [docs/spec/README.md](docs/spec/README.md). The map of the design: [docs/architecture/README.md](docs/architecture/README.md). The glossary: [docs/glossary.md](docs/glossary.md). (All Japanese.)
- Contributing: [CONTRIBUTING.md](CONTRIBUTING.md) (Japanese; how to run the checks, how to open a PR), the development rules [AGENTS.md](AGENTS.md) (Japanese). Reporting a vulnerability: [SECURITY.md](SECURITY.md).

If the two READMEs differ, the Japanese one is the original.

## First installation

From a clone to a running service, you can type the commands from top to bottom. Use bash or zsh on macOS and Linux, and PowerShell on Windows. For updating and rolling back, see "Restart, update and roll back" below.

### 0. Check your tools

Check that these four are installed.

```
git --version
cargo --version
node --version
npm --version
```

- `cargo` should be the one from rustup (if missing: https://rustup.rs ). `node` should be v22.12 or later (Node.js 24 is recommended; if missing: https://nodejs.org ).
- The Rust version is pinned by `rust-toolchain.toml` in the clone, and the first `cargo` installs it automatically (here you only check that cargo exists). Homebrew's `rust` does not read that file. Make sure `which cargo` (on Windows `Get-Command cargo`) points to the `~/.cargo/bin/cargo` of rustup.
- On Windows, building Rust also needs the C++ build tools (rustup tells you).
- Building a distribution takes about 3 GB of disk (measured on Linux). Running the checks (`scripts/check.sh`) also needs cargo-nextest, cargo-deny and Python 3.9 or later, and about 35 GB (measured on Windows). The tools for the checks are described in [CONTRIBUTING.md](CONTRIBUTING.md) (Japanese).

### 1. Clone, build, install, start and check

```
git clone https://github.com/QuantsDig/studio.git studio
cd studio
```

For a fork, replace the URL of `git clone` with your fork's.

To try it side by side with an environment that already runs `quantsdig` (the default home and port 8000), set a different home and an unused port with environment variables before `install`. Type the following commands in the same terminal. The `8000` in this README is an example of the default port; if you set `QUANTSDIG_PORT`, read it as that value. If you set nothing, the default home and port 8000 are used. After setting them, check that the `<home>` in the line `installed build … in <home>` printed by `install` is the place you chose (to check before `install`, run `status` after the build is done: if it answers `not installed in <the value of QUANTSDIG_HOME>`, that home is the one in use).

macOS and Linux:

```
export QUANTSDIG_HOME="$HOME/quantsdig-try" QUANTSDIG_PORT=18000
```

Windows (PowerShell):

```
$env:QUANTSDIG_HOME = "$HOME\quantsdig-try"; $env:QUANTSDIG_PORT = "18000"
```

Now choose the output directory, then build, install, start and check. `D` is the output directory: outside the working tree, in a place that does not exist yet.

macOS and Linux:

```
D="$PWD/../dist-$(git rev-parse --short HEAD)"
scripts/make-dist.sh "$D" &&
  "$D/quantsdig" install "$D" &&
  "$D/quantsdig" start &&
  "$D/quantsdig" doctor
```

Windows (PowerShell):

```
$D = Join-Path (Split-Path -Parent $PWD.Path) ("dist-" + (git rev-parse --short HEAD))
$Q = Join-Path $D "quantsdig.exe"
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\make-dist.ps1 $D
if ($LASTEXITCODE -ne 0) { throw "Build failed" }
& $Q install $D
if ($LASTEXITCODE -ne 0) { throw "Install failed" }
& $Q start
if ($LASTEXITCODE -ne 0) { throw "Start failed" }
& $Q doctor
if ($LASTEXITCODE -ne 0) { throw "Health check failed" }
```

- The first build takes about 10 minutes on Linux (it depends on the machine; a slow one may take 30), including fetching Rust and npm packages. On Windows it took about 42 minutes when measured (a build from scratch with 4 cores, cargo's parallelism set to 2 and a low priority). After the screen build prints `✓ built`, more work still runs. The build is done when the line `make-dist: <output directory> (build <commit>)` appears. If your environment limits how long you can wait, run only the build in the background first, wait for that line, and then type `install` and what follows. On macOS and Linux run `scripts/make-dist.sh "$D"`; on Windows do this:
  ```
  $B = Start-Process powershell -WindowStyle Hidden -PassThru -RedirectStandardOutput "$D.log" -RedirectStandardError "$D.err.log" -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File .\scripts\make-dist.ps1 `"$D`""
  $null = $B.Handle                 # makes ExitCode readable (without it, PowerShell 5.1 leaves it empty)
  Get-Content "$D.log" -Tail 3      # done when the line make-dist: ... (build ...) appears; also check that $B.HasExited is True and $B.ExitCode is 0
  ```
- With uncommitted changes in the working tree, the build stops with `the working tree is dirty`. Clean up the changes shown by `git status` and run it again.
- The output directory gets `quantsdig` (on Windows `quantsdig.exe`; the former command name `qrp` is there too), `BUILD_ID` and `web/`. An existing output directory is not overwritten.
- Keep the output directory; you use it to update and roll back.

### 2. Check that it works

If `doctor` prints three `ok` lines first (running, build, data plane) followed by some `info` lines, it works. The `info` lines include the free space under the data root (new states are written only while at least 10 GB is free).

You can also check with the following.

macOS and Linux:

```
curl -s http://127.0.0.1:8000/api/alive
```

It returns `{"build_id":"<the 40-digit commit ID>"}`.

Windows (PowerShell; do not use `curl`, which is an alias of another command):

```
Invoke-RestMethod http://127.0.0.1:8000/api/alive      # build_id shows the 40-digit commit ID
```

Open the URL printed by `start` (the default is <http://127.0.0.1:8000>) in a browser to see the screens. How to use them is in the [user guide](https://quantsdig.com/docs/) (Japanese; the source text is [docs/handbook/00-intro.md](docs/handbook/00-intro.md)).

- **A build made by these steps has no market data.** To only try the screens, add `--with-demo` to the build (on Windows `make-dist.ps1 $D -WithDemo`): the build then comes with synthetic data and you can run a preview right after installing (what works and what does not is in 1.6 of [runtime.md](docs/spec/runtime.md), Japanese). Real data is fetched under "Data settings" on the screen (see "Connect data and accounts").
- To use it with an AI, the screen "Data settings" → "Connect to AI (MCP)" shows the setting to paste into your AI app, filled in with the values of this environment. Copy it ([what you can ask an AI to do](docs/handbook/16-ai.md), Japanese). Once connected, you can ask, for example:

> Search the Quants Dig Studio handbook for “銘柄別” and explain the difference between the evaluation by stock and a backtest of the whole account.

- To stop it, run `"$D/quantsdig" stop` on macOS and Linux, or `& $Q stop` on Windows, in the same terminal.
- Data and settings (the home) default to `~/.qrp-rs` (on Windows `%USERPROFILE%\.qrp-rs`). To change it, set the environment variable `QUANTSDIG_HOME` before `install`. To run a second copy side by side, set `QUANTSDIG_HOME` to a new place and `QUANTSDIG_PORT` (default 8000) to an unused port, and use the same values from then on. It listens only on `127.0.0.1`.
- The name used during development (QRP) remains in a few places, for where things are stored and for compatibility: `.qrp-rs`, the former command `qrp` (it works the same as `quantsdig`), the former variables `QRP_HOME` and `QRP_PORT` (read only when `QUANTSDIG_HOME` and `QUANTSDIG_PORT` are not set or empty; if both are set to different values it stops), and `crates/qrp-*`. Changing a name would move the place where already fetched data and keys are kept, so they are left as they are.

**When it does not work**

| What you see | Meaning and what to do |
| --- | --- |
| `already installed (build …); use quantsdig update <dist-dir>` | It is already installed in the home. Use `update` under "Restart, update and roll back" |
| `make-dist: … already exists` | The output directory exists. Use another one, or remove it |
| `the Service exited during startup … see <home>/logs/service.log` | Read the last line of that log. With `bind 127.0.0.1:8000: Address already in use` the port is taken (on macOS and Linux find out who holds it with `lsof -i :8000`). If it is not something you may stop, put `QUANTSDIG_PORT=8101` in the environment and run `start` again |
| `the working tree is dirty` | Clean up the changes shown by `git status` and build again |
| `cargo` is not found, or the version is wrong | Put rustup's `~/.cargo/bin` first on the PATH |
| The screen build stops | Node.js is older than 22.12. Check `node --version` |

## Connect data and accounts

| Goal | Where to start |
| --- | --- |
| Fetch daily Japanese stock prices | Enter your own J-Quants API key in Data settings and fetch the data. Set the budget and the minimum number of trading units before you run a preview of Japanese stocks. The fetched data and the key cannot be shared with others. [Fetching and handling the data (Japanese)](docs/handbook/02-data.md) |
| Fetch USD/JPY (daily) | Fetch it on the "USD/JPY" row of Data settings (Bank of Japan; no key) |
| Fetch FX or crypto market data | In Data settings, review and approve the GMO Coin [FX](examples/provider-gmo-fx/README.md) or [crypto](examples/provider-gmo-coin/README.md) provider. Public market data needs no API key. If the sources of these two connections are not in your tree, the build stops (if you do not need them, `--without-connectors`; on Windows `-WithoutConnectors`) |
| Use your own data | Write a provider that hands over a series of your own design (an index, prices of goods and so on). The rows it brings in can be read, with the time from which each may be read, by QQL (`series_rows`) and by `import alt` in a Strategy (`import alt` works in a build made by these steps; a build made with `--with-demo` has it shut). There is not yet a way for the computation to read them as daily prices or as USD/JPY. See the [daily series example](examples/provider-series/README.en.md) and the [guide](docs/provider-guide/README.en.md) |
| Connect an account you have a contract for | As the table below shows, the only connection in the public source that can read an account or place orders is IBKR (paper accounts) |

A provider is a separate program that exchanges JSON with the application over standard input and output. You can write it in any language. Only the person in front of that machine can put one in place and approve it (no screen, API or AI can rewrite the start command). Check the terms of the data's source yourself before you fetch. [Guide](docs/provider-guide/README.en.md) · [Specification (Japanese)](docs/spec/provider.md) · [Read-only template](examples/provider-template/README.en.md) · [Mock provider for checking the shape](examples/provider-mock/README.en.md) · [Guide to hand to an AI](docs/provider-guide/AI.en.md)

What the connections that you can build from the public source do:

| Connection | Market data | Reading an account | Placing orders |
| --- | --- | --- | --- |
| [provider-gmo-fx](examples/provider-gmo-fx/README.md) | Yes (history, latest, subscription; no key) | No | No |
| [provider-gmo-coin](examples/provider-gmo-coin/README.md) | Yes (no key) | No | No |
| [provider-ibkr](examples/provider-ibkr/README.md) (connects to the IB Gateway of Interactive Brokers) | No | Yes (balance, positions, orders, fills) | Only on a paper account and the paper ports. By default it neither connects to nor orders on a live account or a live port |

- The parts of GMO that read an account or place orders are not in the public source. Even with a GMO contract or an API key, the GMO connections built from the public source gain no account or order function.
- The Windows installer version includes a connection for the account and orders of GMO foreign exchange. To use it you need your own GMO account and API key (market data needs no key). The account connection goes from your own machine straight to the GMO API with your own key.
- The orders of this connection can also go to an account with real money, by three routes: orders you check and press by hand on the screen, orders an AI sends through a tool on the screen (only for an account where you turned `ai_trading` on and set a budget), and fully automatic orders for a binding you have marked. An account starts, when you register it, at reading only. The app puts no fixed limit on the size of a manual order (if you set a budget for the account, the budget is the limit). An order an AI sends is limited to 100 units, and to an effective leverage of 2 when it has no stop-loss. The app puts no limit on the size, number or loss of fully automatic orders (what limits them is the stop left with GMO and the margin). If it is wrong, real money moves.
- The connections for the accounts of other companies are not in the public source either. If there is no connection for the company you want, write one that follows the specification. Start read-only, and add orders only after you have checked on a real account that the reading is right (2. of the [guide](docs/provider-guide/README.en.md)). A connection that places orders moves real money if it is wrong.
- Build provider-ibkr yourself with `cargo build --release`, put it in place and approve it by the steps of the guide, and register the account under "Accounts" on the screen (log in to the IB Gateway with the paper account first).

## Explore the source

| Area | Code and documentation |
| --- | --- |
| UI and API | [React frontend](frontend/) · [CLI and service](crates/qrp-cli/) · [Processes](docs/architecture/processes.md) |
| Data ingestion and storage | [Example providers](examples/) · [Provider protocol](crates/qrp-provider/) · [Data layer](crates/qrp-data/) · [Storage](docs/architecture/storage.md) |
| Backtesting | [QQL](crates/qrp-qql/) · [DigScript](crates/qrp-dsl/) · [Strategies](crates/qrp-strategy/) · [Engine](crates/qrp-engine/) · [Daily processing](docs/architecture/strategy-engine.md) |

Most project documentation is in Japanese. [Architecture](docs/architecture/README.md) · [Specifications](docs/spec/README.md) · [Development and testing](CONTRIBUTING.md) · [Known limitations](docs/spec/known-limits.md) · [Security reports](SECURITY.md)

## Restart, update and roll back

In a new terminal, work inside the cloned folder (`studio`) and first put the output directory back: on macOS and Linux the `D=…` line with the same expression as in step 1 (after an update it points to the new output directory), on Windows the first two lines of step 1 (`$D` and `$Q`). Read `quantsdig` below as `"$D/quantsdig"` on macOS and Linux and `& $Q` on Windows. The default home is `~/.qrp-rs` (on Windows `%USERPROFILE%\.qrp-rs`); it is written `<home>` below.

- To restart, run `quantsdig stop` and then `quantsdig start`. Check the current build with `quantsdig status` (`current:` is the build now, `previous:` the one you can go back to).
- To update, run the following in the cloned folder. Before `git pull`, make sure the working tree has no changes (`git status` is clean). A running Service restarts on the same port with the new build. A data fetch in progress is interrupted then, so let it finish first.

macOS and Linux:

```
git pull
D="$PWD/../dist-$(git rev-parse --short HEAD)"
scripts/make-dist.sh "$D" &&
  "$D/quantsdig" update "$D" &&
  "$D/quantsdig" doctor
```

Windows (PowerShell):

```
git pull
$D = Join-Path (Split-Path -Parent $PWD.Path) ("dist-" + (git rev-parse --short HEAD))
$Q = Join-Path $D "quantsdig.exe"
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\make-dist.ps1 $D
if ($LASTEXITCODE -ne 0) { throw "Build failed" }
& $Q update $D
if ($LASTEXITCODE -ne 0) { throw "Update failed" }
& $Q doctor
if ($LASTEXITCODE -ne 0) { throw "Health check failed" }
```

- To go back, run `quantsdig rollback`. A running Service restarts on the build you went back to. You can go back only one build: with `previous:` of `status` at `none`, and on a second try, it fails with `no previous build to roll back to`. `rollback` removes the builds newer than the one you went back to from `<home>/releases/`, so to move forward again, run `update` with the new output directory you kept.
- `update` and `rollback` do not change the data root (`<home>/data`: fetched data, API keys, Settings, saved indicators and Strategies). For a build that changes the storage format, follow that build's notes: rebuild the data root and fetch again. If you delete `<home>/data` after `quantsdig stop`, the API keys, Settings, saved indicators and Strategies go too. Before updating, read the [changelog](CHANGELOG.md) and the [explanation of the data format (Japanese)](docs/handbook/02-data.md).

Opening it from another machine or a phone (Tailscale, a home LAN, the remote entry for sessions in the cloud), starting at login (macOS only), running a second Service with another home, and how an AI app is registered over MCP (including the differences on Windows) are in 1.2, 1.3, 1.7 and 1.8 of [runtime.md](docs/spec/runtime.md) (Japanese).

## About this development

This repository is developed with AI (Claude, ChatGPT, Codex and others); this is separate from the AI that connects to the product over MCP.

> "former Issue N", "former PR N" and "former number N" in the text and comments are numbers of a private tracker used before this repository existed. They do not refer to issues or pull requests with the same numbers in this repository. Issues that were still open in that tracker are rewritten for the public and added to this repository's Issues as they are ready, under different numbers (the table of the correspondence is not published).
