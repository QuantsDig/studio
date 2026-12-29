<!-- i18n: source=README.md sha256=30a1ff720357 -->
English edition of [README.md](README.md) (the Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when it changed after this text was written). The checking tools print Japanese by default; add `--lang en` to get English lines (the order of the lines and the exit code are the same).

# A template for building your own provider (read-only)

The smallest starting point for building your own **provider**, a program that connects to a broker or an exchange. The whole way of building one is in [docs/provider-guide/README.en.md](../../docs/provider-guide/README.en.md), and the document you hand to an AI so that it builds one is [docs/provider-guide/AI.en.md](../../docs/provider-guide/AI.en.md).

- `provider.py`: a read-only provider that runs on the Python standard library alone. If you run it as it is, it returns one empty account. Replace the three functions marked `★ここを書く` ("write here") with code that calls your company's API.
- `provider.json`: the declaration you put in QuantsDig. Change the `<…>` in `command` to absolute paths of your environment (`python3` itself too, as an absolute path. You can find it with `which python3`, or on Windows `where python`. A relative path cannot be used).

## Check it

```
python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-template/provider.py
```

On Windows, read `python3` in this guide as `python` or `py -3` (`python3` can be the entrance to the Microsoft Store and may not work). On a Windows with several Pythons, `py -3` is not always the newest (it may point to an old one and stop with "3.9 or later is needed"). Look at the list with `py -0` and name the version, for example `py -3.14`.

The output of the checking tools (`conformance.py`, `story_check.py` and `pit_check.py`) is UTF-8. What goes to the screen can be read as it is. **When you write it to a file**: in PowerShell 5.1, first run `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` and then run the tool (if you do not, the Japanese text is garbled). `>` of cmd is fine as it is (it writes UTF-8 bytes).

If it prints `適合: 落ちた検査なし` (with `--lang en`, `Conformance: no check failed`), the shape of the exchange is right. `--readonly` never sends an order (`orders.place`, `orders.cancel`).

The sample of a provider that also places orders is [examples/provider-mock/](../provider-mock/README.en.md) (a mock). Do not run the check without `--readonly` against something that connects to a real account.
