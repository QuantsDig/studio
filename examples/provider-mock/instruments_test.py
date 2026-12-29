#!/usr/bin/env python3
"""conformance.py の 14(銘柄の宣言 instruments。任意・案)が、整った宣言を通し、取り違えうる宣言を落とすことの試験。

提供元の代わりの小さな相手(下の `serve`)を子プロセスとして起動し、検査の関数 `check_instruments` を直接呼ぶ。
相手は、固定の表に無い架空のペア(LUM/JPY・VRX/LUM)を `instruments` で宣言する。`kind` で、整った宣言と、
1か所だけ壊した宣言を作り分ける。宣言の無い提供元は対象なし(今までの宣言は変わらない)。

    python3 examples/provider-mock/instruments_test.py
"""

import json
import os
import sys
import unittest
import warnings
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import conformance  # noqa: E402

warnings.simplefilter("ignore", ResourceWarning)

GOOD = [
    {"key": "LUM_JPY", "display": "LUM/JPY", "base": "LUM", "quote": "JPY",
     "price_digits": 3, "tick": "0.001", "pip": "0.01", "synthetic": True},
    {"key": "VRX_LUM", "display": "VRX/LUM", "base": "VRX", "quote": "LUM",
     "price_digits": 5, "tick": "0.00001", "pip": "0.0001", "synthetic": True},
]


def declared(kind):
    """kind ごとの `instruments`(None は宣言なし)と、spec の execution。"""
    listed = [dict(i) for i in GOOD]
    execution = "SIMULATED"
    if kind == "none":
        return None, execution
    if kind == "reordered":
        listed.reverse()
    elif kind == "tick-finer-than-digits":
        listed[0]["tick"] = "0.0001"            # 桁は3なのに、刻みは4桁
    elif kind == "pip-not-multiple":
        listed[0]["pip"] = "0.0105"
    elif kind == "digits-as-number":
        listed[0]["price_digits"] = "3"
    elif kind == "keys-differ-from-symbols":
        listed[1]["key"] = "VRX_QIN"
    elif kind == "duplicate-key":
        listed[1]["key"] = "LUM_JPY"
    elif kind == "duplicate-display":
        listed[1]["display"] = "LUM/JPY"
    elif kind == "missing-tick":
        del listed[0]["tick"]
    elif kind == "synthetic-on-api":
        execution = "API"
    elif kind == "lowercase-key":
        listed[0]["key"] = "lum_jpy"
    elif kind == "key-too-long":
        listed[0]["key"] = "L" * 17
    elif kind == "synthetic-mismatch":
        listed[0]["synthetic"] = False
    elif kind == "too-many":
        listed = [{"key": "K%03d" % n, "display": "K%03d/JPY" % n, "base": "K%03d" % n, "quote": "JPY",
                   "price_digits": 3, "tick": "0.001", "pip": "0.01", "synthetic": True} for n in range(257)]
    elif kind in ("drifts-after-restart", "drifts-between-calls"):
        listed[0]["price_digits"], listed[0]["tick"] = (4, "0.0001")  # 2回目の宣言(serve が選ぶ)
    return listed, execution


def serve(kind, state=None):
    """相手の本体: hello・spec・market.history に答える。値は宣言した桁・刻みで返す(kind が崩さない限り)。"""
    listed, execution = declared(kind)
    keys = [i["key"] for i in (listed or GOOD)]
    symbols = [i["key"] for i in GOOD] if kind == "keys-differ-from-symbols" else keys
    calls = 0
    if kind == "drifts-after-restart":
        # 1つ目の process は整った宣言、2つ目(起動し直し)は桁を変えた宣言を出す。
        first = not os.path.exists(state)
        open(state, "w").write("started")
        if first:
            listed, _ = declared("good")
    for line in sys.stdin:
        request = json.loads(line)
        method, params = request["method"], request.get("params") or {}
        out = {"id": request["id"]}
        now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        if method == "hello":
            out["result"] = {"protocol": "0.2", "provider": {"name": "peer", "version": "1"}, "epoch": "e1", "now": now}
        elif method == "spec":
            calls += 1
            now_listed = declared("good")[0] if kind == "drifts-between-calls" and calls == 1 else listed
            dataset = {"id": "fx.m1", "shape": "bar", "class": "FX", "symbols": symbols,
                       "granularity": {"MIN1": {"from": "2026-01-01T00:00:00Z", "max_span_s": 86400}},
                       "sides": ["BID", "ASK"], "fields": [], "access": "GRANTED"}
            if now_listed is not None:
                dataset["instruments"] = now_listed
            out["result"] = {"provider": {"name": "peer", "version": "1"}, "protocol": {"min": "0.2", "max": "0.2"},
                             "kind": "external", "execution": execution, "x-synthetic": True, "features": {},
                             "markets": {"FX": {"market.history": {"access": "GRANTED", "datasets": [dataset]}}}}
        elif method == "market.history":
            symbol = params.get("symbol")
            if kind == "accepts-undeclared":
                symbol = keys[0]
            if symbol not in keys:
                out["error"] = {"code": "INVALID_PARAMS", "message": "宣言した symbols にない",
                                "retryable": False, "needs_human": False}
            else:
                digits = 3 if symbol == "LUM_JPY" else 5
                if kind == "too-many-digits":
                    digits += 1
                price = "%.*f" % (digits, 99.5 if digits < 5 else 0.5)
                row = {"t": params["from"], "bid": [price] * 4, "ask": [price] * 4}
                out["result"] = {"rows": [row], "final_through": now}
        elif method == "ping":
            out["result"] = {"at": now}
        else:
            out["error"] = {"code": "METHOD_NOT_FOUND", "message": method, "retryable": False, "needs_human": False}
        sys.stdout.write(json.dumps(out) + "\n")
        sys.stdout.flush()


def peer(kind, state=None):
    return [sys.executable, "-B", os.path.abspath(__file__), "--peer", kind] + ([state] if state else [])


def run(kind, mock=True, state=None):
    del conformance.NOTES[:]
    conformance.check_instruments(peer(kind, state), mock)


class Instruments(unittest.TestCase):
    def test_a_made_up_pair_declared_by_instruments_passes_in_any_order(self):
        run("good")
        run("reordered")
        run("good", mock=False)
        self.assertTrue(any(kind == "declared" for kind, _ in conformance.NOTES))

    def test_a_provider_without_instruments_is_not_asked(self):
        with self.assertRaises(conformance.Skip):
            run("none")

    def test_the_declarations_that_could_mix_up_the_price_are_stopped(self):
        for kind in ("tick-finer-than-digits", "pip-not-multiple", "digits-as-number", "keys-differ-from-symbols",
                     "duplicate-key", "duplicate-display", "missing-tick", "synthetic-on-api"):
            with self.assertRaises((AssertionError, KeyError, TypeError), msg=kind):
                run(kind, mock=False)

    def test_the_names_and_the_limits_of_the_declaration_are_checked(self):
        for kind in ("lowercase-key", "key-too-long", "synthetic-mismatch", "too-many"):
            with self.assertRaises((AssertionError, KeyError, TypeError), msg=kind):
                run(kind, mock=False)

    def test_changing_the_digits_of_the_same_key_is_stopped(self):
        # 同じ process で2回目の spec が変わる / 起動し直したら変わる。
        with self.assertRaises(AssertionError):
            run("drifts-between-calls", mock=False)
        import tempfile
        state = os.path.join(tempfile.mkdtemp(), "state")
        with self.assertRaises(AssertionError):
            run("drifts-after-restart", mock=False, state=state)

    def test_values_beyond_the_declared_digits_and_undeclared_symbols_are_stopped(self):
        for kind in ("too-many-digits", "accepts-undeclared"):
            with self.assertRaises(AssertionError, msg=kind):
                run(kind)
            run(kind, mock=False)  # 宣言の形だけなら通る(行の検査は --mock の相手でだけ)


if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[1] == "--peer":
        serve(sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else None)
    else:
        unittest.main(testRunner=unittest.TextTestRunner(stream=sys.stdout, verbosity=2))
