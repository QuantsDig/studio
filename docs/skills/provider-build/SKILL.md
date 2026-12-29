---
name: provider-build
description: Help the person write a QuantsDig provider of their own, the small program that connects QuantsDig to a broker or a market-data API over one-JSON-per-line stdio. Covers where the spec, the guide for AI, the read-only template and the conformance checker are on this PC, the order of the work, and what never to do with keys and real accounts. Use when the person asks to connect a broker, an exchange or a data source that QuantsDig does not ship.
---

# Writing a provider

A provider is a separate program that QuantsDig starts as a child process. It reads requests from stdin and writes answers to stdout, one JSON object per line. QuantsDig only looks at what the provider declares in `spec`, never at the company's name. This server's tools do not write or start providers: the person places and approves one on the QuantsDig screen.

## Read these first

Every version of QuantsDig carries the kit, in a folder named `provider-kit`:

- Windows app: `%LOCALAPPDATA%\Quants Dig Studio\dist\provider-kit\`
- Any install: `provider-kit/` inside the version folder of this server, `<QUANTSDIG_HOME>/releases/<the line of QUANTSDIG_HOME/current>/provider-kit/`

The kit keeps the repository's paths:

- `docs/provider-guide/AI.md`: your instructions for this work. Read it whole before writing code. Where this skill and AI.md differ, AI.md wins.
- `docs/provider-guide/README.md`: the person's steps, including placing the provider and approving it.
- `docs/spec/provider.md`: the full Provider Spec. Where the guides and the spec differ, the spec wins.
- `examples/provider-template/`: a read-only template in Python (fill in the three functions marked `★ここを書く`).
- `examples/provider-mock/conformance.py`: the conformance checker; `mock_provider.py` is a worked example that also places orders.
- `provider-kit.md`: all of the above in one file.

If you cannot read files on this PC, ask the person to attach `provider-kit.md`. Do not write a provider from memory of this skill alone.

## The order of the work

1. Ask the person which company and API, and where its official documentation is. Do not call an endpoint the documentation does not describe.
2. Ask whether that company's terms allow API use and a program of one's own. The person reads the terms and decides; you do not vouch for them.
3. Start read-only: accounts, balance, positions. Check with `python3 examples/provider-mock/conformance.py --readonly -- <the command of the provider>` until it reports no failed checks.
4. Add market data, and orders only after reads match the real account and the person asks for orders explicitly. Try orders on a demo or paper account first.

## Never

- Never put a key, password, token or account number into code, the declaration, logs, examples or this conversation, and never ask the person to paste one. Declare it in `params` with `kind: "secret"`: the person enters it on the QuantsDig screen and the provider receives it in `hello`.
- Never run the checker without `--readonly` against a provider connected to a real account: that run places orders.
- Never send prices, balances or holdings anywhere but the company's own API, and never print anything but protocol JSON to stdout (logs go to stderr).
- Never declare in `spec` a feature the provider does not implement.
