<!-- i18n: source=README.md sha256=46b00d055e35 -->
# Quants Dig Studio

Quants Dig Studio (the command is `quantsdig`). A research platform where you write a trading idea, then check it by running a preview (a trial calculation) over a past period. It works on Japanese stocks (daily bars) and FX (minute bars). QRP (Quant Research Platform) is an internal name used during development; it remains in the home `~/.qrp-rs` and in the former command `qrp`.

**Where to start**: to try it with no key and no real data, build a distribution with `--with-demo` (1.1) and install and start it (2); then you can run a preview on synthetic data right away. To use real J-Quants data, go through 1 and 2, then to 3 (fetching data on the screen and running a preview; not yet translated, see the Japanese README).

**This is the English edition of [README.md](README.md) (the Japanese original), first edition 2026-12-27.** It covers what you need to **build, install and start QuantsDig and try it on synthetic data** (the sections up to "2. Install and start"). The rest is **not yet translated**; where this text reaches one of those sections it says so and points to the Japanese. If the two differ, the Japanese is the original. Some sentences you will meet are still in Japanese: the messages of the QuantsDig Service and the screens that are not translated yet (for example the errors of QQL), and the documents under `docs/` other than the Provider SDK.

- Specification (the source of truth): [docs/spec/README.md](docs/spec/README.md) (Japanese; the Provider SDK parts also have English editions, see [docs/provider-guide/README.en.md](docs/provider-guide/README.en.md))
- Development rules: [AGENTS.md](AGENTS.md) (Japanese)
- Glossary: [docs/glossary.md](docs/glossary.md) (Japanese)
- Contributing: [CONTRIBUTING.md](CONTRIBUTING.md) (Japanese; how to run the checks, how to change only the screen, how to open a PR)
- License: free. You may use it to verify, research and trade with your own funds (companies may too). You may not provide it for payment or use it for payment on behalf of others. You can fork it with GitHub's fork feature, but you may not redistribute it in any other way. For the exact terms, see [LICENSE](LICENSE) (Japanese; this is the original). The English reference translation is [LICENSE.en](LICENSE.en); if the two differ, the Japanese text prevails

## What works from the source alone, and what needs something else

In the table below, "Included in this source" means that the source of that part is in your clone (your tree). A feature that needs a part that is not in your tree cannot be used from that tree.

| What you want to do | What you need | Included in this source? | When it is missing |
| --- | --- | --- | --- |
| Synthetic-data demo | Nothing (no key, contract, account or connection part) | Yes. Add `--with-demo` when you build the distribution (1.1) | Without it no synthetic data is put in, and you fetch real data in the data settings. While the data is synthetic, Paper (operations), practice and QQL runs are refused |
| Real data for Japanese stocks | A J-Quants API key (each person's own contract; the fetched data and the key cannot be shared with other people; when you cancel you delete what you fetched, and when you lower the plan you delete what only the higher plan could fetch, together with their copies and with any derived data from which the original can be restored, yourself; for the timing and for add-ons, check the table "解約・プラン変更を行う場合" on J-Quants' usage page) | The fetching code is included (a built-in source). The key and the data are not | There is no real data for Japanese stocks until you save the key and fetch (section 3 of the Japanese [README.md](README.md)). The Free plan cannot fetch the latest 12 weeks, so it cannot serve a daily decision |
| USD/JPY from the Bank of Japan (daily) | Nothing (no key) | The fetching code is included (a built-in source) | There is no value until you fetch it in the "USD/JPY" row of the data settings (step 5 of section 3 of the Japanese README) |
| Real data for FX and crypto assets (1-minute bars) | For both FX and crypto assets, reading GMO Coin's public prices needs neither a key nor an account. The connection part that takes the data in | Only when the sources of the connections (`examples/provider-gmo-fx` and `examples/provider-gmo-coin`) are in your tree. Whether they go into a distribution is decided after each company's terms are checked (that no authentication is needed is a separate matter from whether the data may be handed out) | If they are not, `scripts/make-dist.sh` stops. `--without-connectors` builds a distribution without connections, but it cannot fetch 1-minute bars of FX or crypto assets (no built-in source has them; the synthetic bars of the demo are the exception) |
| Paper (a virtual account's operation) | Real data for Japanese stocks (J-Quants). No brokerage account | Yes | Refused while the data is synthetic (1.1) |
| Orders tied to an account | The connection part that handles that account, and an account at that company. The GMO connection in the published source has no account or order part: it only reads prices, with no key. To read a GMO FX account you need a connection that has that part and an API key (the permission to look up assets), and to place an FX order from it, an API key with the order permission | The candidate connections are the two GMO ones (FX and crypto assets); whether they go into a distribution is decided after each company's terms are checked. They are included only when their sources are in your tree (the crypto-asset connection has no account reading or orders). No connection that sends stock orders is in the distribution | An account with no connection gets order proposals but has nowhere to send them |

What each connection needs is in [examples/provider-gmo-fx/README.md](examples/provider-gmo-fx/README.md) and [examples/provider-gmo-coin/README.md](examples/provider-gmo-coin/README.md) (Japanese). To write a connection of your own, see [docs/provider-guide/README.en.md](docs/provider-guide/README.en.md).

## First install (Mac)

This section alone takes you from `git clone` to a preview, an update and a rollback. The operations are specified in [runtime.md](docs/spec/runtime.md) and the screens in [data.md](docs/spec/data.md) and [strategy.md](docs/spec/strategy.md) (both Japanese).

**Prerequisites**: git, Rust (rustup), Node.js and npm.

| Tool | Version / how to install | When you need it |
| --- | --- | --- |
| Rust | Install with rustup. The version is pinned by `rust-toolchain.toml` (the same file also installs rustfmt, clippy and the `wasm32-unknown-unknown` target), and the first `cargo` installs it automatically. If `cargo` is not on the PATH, the tests that call cargo fail. Homebrew's `rust` does not read this file. If Homebrew's `cargo` comes first on the PATH, that one is used (it works only when its version is the same as the pinned one). Check that `which cargo` points to `~/.cargo/bin/cargo` (rustup) and that the version printed by `cargo --version` is the `channel` of `rust-toolchain.toml`. If not, put `~/.cargo/bin` first on the PATH (for example `export PATH="$HOME/.cargo/bin:$PATH"`) | Building a distribution; checks |
| Node.js and npm | Node.js 24 (the same as GitHub's workflow). Building the screen needs 22.12 or later | Building a distribution; checks |
| cargo-nextest | `cargo install --locked cargo-nextest` (on macOS `brew install cargo-nextest` also works) | Checks (`rust` of `scripts/check.sh`) |
| cargo-deny | `cargo install --locked cargo-deny` | Checks (`deps` of `scripts/check.sh`; also part of running it with no argument) |
| Python | **3.9 or later**. Some Rust tests start the sample providers (`examples/`) and the Python tools. On Mac and Linux the name searched is `python3`; on Windows `python`, `py -3` and `python3`, in that order. If no 3.9 or later is found, those tests **fail**, saying which name answered with which version (if a 3.8 comes first on the Windows PATH, the tests that use Python fail; put 3.9 or later first on the PATH) | Checks |

To build a distribution and use it, the first three rows (git, Rust, Node.js) are enough. You need the last rows only to run the checks. Building and checking take about 35 GB of disk (measured on Windows), so 50 GB or more of free space is comfortable. The checks need neither a J-Quants API key nor real data; they run on synthetic data only. The only network the checks use is fetching cargo and npm packages, and cargo-deny reading the RustSec advisories (the reason for these tools is in [verification.md](docs/spec/verification.md#1-toolchain-gate), Japanese).

**Home and port**: QRP uses only the home `~/.qrp-rs` (change it with `QUANTSDIG_HOME`; the former name `QRP_HOME` is also read) and port 8000 (change it with `QUANTSDIG_PORT`; the former name `QRP_PORT` is also read), and it binds only to `127.0.0.1`. To try a second copy on another port, run for example `QUANTSDIG_PORT=8101 quantsdig start`.

### 1. Build a distribution

Run this at the top of your clone (with no uncommitted changes). The output directory must be outside the working tree and must not exist yet.

```
scripts/make-dist.sh ~/qrp-dist/$(git rev-parse --short HEAD)
```

If it ends with `make-dist: <output directory> (build <commit>)`, the output directory now has `quantsdig` (and `qrp`, the former name), `BUILD_ID` and `web/`. If it says `the working tree is dirty`, clean up the changes shown by `git status` and run it again. The first run takes a few minutes, including fetching Rust and npm packages. It stops here if the sources of the GMO connections (`examples/provider-gmo-fx` and `provider-gmo-coin`) are not in your tree. If a distribution without connections is fine, add `--without-connectors` (on Windows `-WithoutConnectors`). GMO then does not appear in the list and everything else works the same; the result names the connections that are not included in its last line.

On Windows, run `powershell -ExecutionPolicy Bypass -File scripts\make-dist.ps1 <output directory>` in PowerShell. The output directory gets `quantsdig.exe` (and `qrp.exe`), `BUILD_ID` and `web\`, and the default home is `%USERPROFILE%\.qrp-rs`. Windows support is in progress: you can build a distribution, install, start, stop and save a key (with an ACL that only you can read). Running all the tests on Windows is still to come.

### 1.1 Try it with no key and no real data (the synthetic-data demo)

Without a J-Quants API key you can still try the screen and the preview on synthetic data. Add `--with-demo` when you build the distribution (it puts the synthetic data in and gives a distribution of the same shape as the one you hand to other people).

```
scripts/make-dist.sh ~/qrp-dist/$(git rev-parse --short HEAD) --with-demo
```

`quantsdig install` puts the synthetic data in `demo/` under the data root (it does not if the data root already has data). On Windows, add `-WithDemo` to the `make-dist.ps1` command of step 1 (it does what `--with-demo` does). If you then start as in step 2 below, you can open the screen and run a preview without the key saving of step 3. To run the synthetic-only web demo in a container, see [deploy/web-demo/README.md](deploy/web-demo/README.md). While the data is synthetic, Paper, practice and QQL runs are refused, and the FX preview and the parameter-sweep preview run without leaving a record (and do not count toward the number of trials after you switch to real data). What works, what does not, and how to switch to real data are in section 1.6 of [runtime.md](docs/spec/runtime.md) (Japanese). The values of the synthetic data are made up and are not the record of any instrument.

### 2. Install and start

```
D=~/qrp-dist/<the directory name you built in step 1>
$D/quantsdig install $D        # installed build <commit> in ~/.qrp-rs
alias quantsdig='${QUANTSDIG_HOME:-$HOME/.qrp-rs}/releases/$(cat ${QUANTSDIG_HOME:-$HOME/.qrp-rs}/current)/quantsdig'   # call the installed build's quantsdig (put this in ~/.zshrc; it follows `QUANTSDIG_HOME` if you installed into another home)
quantsdig start                # started build <commit> (pid …, http://127.0.0.1:8000)
quantsdig doctor               # three `ok` lines mean it works (some `info` lines may follow)
```

On Windows (PowerShell), the installed build's `quantsdig.exe` is at `<home>\releases\<build>\quantsdig.exe`, where `<build>` is the one line of `<home>\current` (the default home is `%USERPROFILE%\.qrp-rs`). To change the home or the port, set the environment variables before you install. They are gone when you close the window, so set the same values again when you open a new one.

```
$env:QUANTSDIG_HOME = "D:\qrp-home"      # default: %USERPROFILE%\.qrp-rs
$env:QUANTSDIG_PORT = "8101"             # default: 8000
$D = "$env:USERPROFILE\qrp-dist\<the directory name you built in step 1>"
& "$D\quantsdig.exe" install $D          # installed build <commit> in <home>
$H = if ($env:QUANTSDIG_HOME) { $env:QUANTSDIG_HOME } else { "$env:USERPROFILE\.qrp-rs" }
$Q = "$H\releases\$((Get-Content "$H\current").Trim())\quantsdig.exe"   # the installed build's quantsdig.exe
& $Q start                               # started build <commit> (pid …, http://127.0.0.1:8101)
& $Q doctor                              # three `ok` lines mean it works
```

From here on, read `quantsdig status`, `quantsdig stop` and so on as `& $Q status` and `& $Q stop` on Windows.

- If it says `already installed (build …); use quantsdig update <dist-dir>`, it is already installed in `~/.qrp-rs`. Use `update` of step 4.
- If `quantsdig start` ends with `the Service exited during startup … see ~/.qrp-rs/logs/service.log`, read the last line of that log. With `bind 127.0.0.1:8000: Address already in use` the port is taken (find out who holds it with `lsof -i :8000`). If it is not something you may stop, start on another port, for example `QUANTSDIG_PORT=8101 quantsdig start` (`update` and `rollback` restart on that port).
- The Service runs only when you started it by hand with `quantsdig start`. After the Mac restarts or you log out, run `quantsdig start` again (`service: stopped` in `quantsdig status` tells you). To start it automatically at every login, run `quantsdig autostart on` once (turn it off with `quantsdig autostart off`; a Service stopped with `quantsdig stop` stays stopped until the next login; macOS only).

Open the URL that `quantsdig start` printed (`http://127.0.0.1:8000`) in a browser. With the demo distribution of 1.1 you can go straight to the screens and run a backtest on the synthetic data. The shortest way:

1. Show the screens in English: under "Data settings" (`/setup`), choose English under "Language". The choice is kept on this device. Some screens are still in Japanese; the screen shows the Japanese words for them.
2. Press "Open the sample" in the guide of the home screen (`/`), which is shown while the screens run on synthetic data. "Strategy" (`/strategies`) has a link too, reading "open the sample", while no Strategy is saved (the page is `/strategies/new/sample`). To try your own Strategy, create or choose one under "Strategy".
3. Check the backtest conditions. They start filled in: the period (the latest year), "Initial cash" 1,000,000, "Commission rate" 0 and "Slippage" 10 (bps). Only the "Holding limit" (the number of instruments held at once) starts empty: enter a number or press "No limit".
4. Press "Run backtest" ("試算する" on the Japanese screen). The result is on the same screen.

### Using QuantsDig from an AI app over MCP

`quantsdig mcp` opens an MCP server over stdio (there is no URL). Register `quantsdig mcp --read-only` with the AI. It exposes only `status`, `doctor` and the Strategy tools that do not save (`strategy_list`, `strategy_check`, `strategy_preview`, `strategy_details`, `qql_run`, `qql_examples`). It does not expose `install`, `update`, `rollback`, `start`, `stop` or `strategy_save`, and it does not run them if the AI calls them by name. The Strategy tools use the running Service (`quantsdig start`). Plain `quantsdig mcp` (without `--read-only`) does not expose `install` and `update` either, because they run the binary of the directory they are given. Register `quantsdig mcp --with-install` only when you want the AI to use those two.

Make the registered command point through `current`, so that it stays valid when `update` changes the build (if you write `releases/<build>/quantsdig` directly, it stops starting once that build is removed). In the ChatGPT desktop app (and Codex), choose "STDIO" under "MCP servers" in the settings and enter the same command, or write this in `~/.codex/config.toml` (`<user>` is your user name):

```toml
[mcp_servers.qrp]
command = "/bin/sh"
args = ["-c", "exec \"$QUANTSDIG_HOME/releases/$(cat \"$QUANTSDIG_HOME/current\")/quantsdig\" mcp --read-only"]
env = { QUANTSDIG_HOME = "/Users/<user>/.qrp-rs" }
```

The TOML example above is for macOS and Linux (it uses `/bin/sh` and `$QUANTSDIG_HOME/current`). On Windows it does not apply: the setting points directly at `releases\<build>\quantsdig.exe` of the current build instead of following `current`, so after an `update` changes the build, copy the setting again from the screen ("Data settings" → "Connect to AI (MCP)"; use the JSON or TOML shown there, not the example above).

Under "Data settings" the screen has a part titled "Connect to AI (MCP)" with this setup filled in with the values of your environment (JSON and TOML), which you can copy and paste. `QUANTSDIG_PORT` is not needed (the port is taken from `run/service.pid` in `QUANTSDIG_HOME`). For Claude Desktop, write the same `command`, `args` and `env` under `mcpServers` in `claude_desktop_config.json`. `quantsdig help` (or `quantsdig mcp --help`) prints what each operation does and how `mcp` is registered.

## How the code is organized

**About this development**: this repository is developed with AI (Claude, ChatGPT, Codex and others). This is separate from the AI that connects to the product over MCP, which the handbook describes under "asking an AI". The owner (the person who decides this project) decides the plan, the priorities, whether to publish, and the wished time of a release. Design, implementation, review and verification are done by AIs with separate roles. A change is taken in after the checks (`scripts/check.sh`) and a review by someone other than its author, and a build that is handed out gets a further confirmation by the verification role. In the documents, "the review role", "the verification role", "the development role" and "the planning role" mean those roles, and "the user" means the owner. The source of truth for the specification is `docs/spec/`: what the owner decided carries a date and a phrase such as "user decision" or "user instruction", and a value an AI chose when the owner left the judgment to it is marked "default" ([docs/spec/README.md](docs/spec/README.md)). The rules are in `AGENTS.md`. The numbers such as "former Issue N" in the text are numbers of the private records before publication, as the note at the end of this file says.

The code is a Cargo workspace: `crates/qrp-data` (taking in received answers; storing, publishing and reading the Data Plane), `crates/qrp-dsl` (parsing, checking and canonical form of DigScript, the evaluator, universe decisions), `crates/qrp-engine` (the quantity engine), `crates/qrp-strategy` (checking a Strategy definition and its quantity preview), `crates/qrp-cli` (the operations CLI and the Service: HTTP API, serving the screen, the Worker. The command is `quantsdig`; the former name `qrp` still works the same way. A distribution is built with `scripts/make-dist.sh`). The screen is TypeScript / React in `frontend/`. For what is implemented, see [docs/spec/README.md](docs/spec/README.md).

## Not yet translated

These sections are in the Japanese [README.md](README.md). You do not need them to try the synthetic-data demo above.

- **Opening the screen from another machine**: from an iPhone or another machine over Tailscale; from an iPad on the home LAN; running QQL and registering Strategies from a cloud session (the remote entry). These widen who can reach the Service, so read the Japanese text before you use them.
- **3. Fetching data on the screen and running a preview** with a real J-Quants key: saving the key, the rate limit by plan, the plan check, the fetch, the Free plan, the daily fetch, and what to do after you stop a contract. The J-Quants terms apply to the data you fetch (it cannot be shared with other people), so read the Japanese text and the handbook pages it names ([`docs/handbook/02-data.md`](docs/handbook/02-data.md)).
- **4. Updating to a new build and rolling back** (`quantsdig update`, `quantsdig rollback`). In short: build a new distribution as in step 1, run `quantsdig update <the new directory>`, and go back one build with `quantsdig rollback`. The data root (`~/.qrp-rs/data`) is not changed by either.
- **Checks for development** (`scripts/check.sh`).

> "former Issue N", "former PR N" and "former number N" in the text and comments are numbers of a private tracker used before this repository existed. They do not refer to issues or pull requests with the same numbers in this repository. Issues that were still open in that tracker are rewritten for the public and added to this repository's Issues as they are ready, under different numbers (the table of the correspondence is not published).
