#!/usr/bin/env python3
"""現物と CFD を別の市場コード(JP と JPCFD)で持つ形の試験(案を試す物。Provider Spec の決まりではない)。

`provider.py`(合成の提供元)と、同梱の `provider-mock`(旧い提供元の代わり)を子プロセスとして起動し、
**送る前の門**(本体がやるべき確認の参照。この試験の中の `Gate`。本体の実装ではない)を通して、15の場合を確かめる。
どの場合も、断る時に現物の注文へ落ちていないこと(提供元の `orders.list` に現物の注文が増えていないこと)を見る。

    python3 examples/provider-synth-cfd/cfd_scenarios_test.py

銘柄は合成(ZZ010 など。英字で始まる=証券コードの割り当てに無い形)。値はすべて作りもの。
"""

import json
import os
import re
import subprocess
import sys
import unittest
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
MOCK = os.path.join(HERE, "..", "provider-mock", "mock_provider.py")
TODAY = "2026-12-28"


class Peer:
    """標準入出力で話す提供元の子プロセス。通知の行(id の無い行)は読み飛ばす。"""

    def __init__(self, command, env=None, stage=None):
        merged = dict(os.environ)
        merged.update(env or {})
        self.proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                     env=merged, encoding="utf-8")
        self.serial = 0
        params = {"protocol": {"min": "0.1", "max": "0.2"}, "client": {"name": "test", "version": "0"}}
        if stage is not None:
            params["stage"] = stage
        self.call("hello", params)
        self.spec = self.call("spec")["result"]

    def call(self, method, params=None):
        self.serial += 1
        self.proc.stdin.write(json.dumps({"id": self.serial, "method": method, "params": params or {}}) + "\n")
        self.proc.stdin.flush()
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("提供元が終わった")
            reply = json.loads(line)
            if reply.get("id") == self.serial:
                return reply

    def orders(self):
        return self.call("orders.list")["result"]["orders"]

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=10)
        finally:
            self.proc.stdout.close()


class Refused(Exception):
    def __init__(self, reason):
        super().__init__(reason)
        self.reason = reason


_INSTANT = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


def parse_instant(text):
    if not isinstance(text, str) or not _INSTANT.match(text):
        return None
    try:
        return datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
    except ValueError:
        return None


class Gate:
    """本体が提供元へ CFD の注文を送る前にやる確認の参照(案)。通らなければ、提供元へ何も送らない。"""

    def __init__(self, peer, today=TODAY):
        self.peer, self.today = peer, today
        self.serial = 0

    def declared(self):
        place = ((self.peer.spec.get("markets") or {}).get("JPCFD") or {}).get("orders.place") or {}
        return place.get("access") == "GRANTED"

    def usable_terms(self, symbol, day):
        """判断日 day に使える条件の行(知っていた・効いていた最新の行)。使えなければ断る理由で Refused。"""
        if not self.declared():
            raise Refused("NOT_DECLARED")
        answer = self.peer.call("products.terms", {"underlying": {"market": "JP", "symbol": symbol},
                                                   "kind": "CFD", "at": day})
        if "error" in answer:
            raise Refused("TERMS_UNREADABLE")
        result = answer["result"]
        if result["history"] == "CURRENT_ONLY" and day < self.today:
            raise Refused("CURRENT_ONLY_PAST")  # 今の条件しか言えない提供元を、過去の判断日に当てない
        # 判断の時刻は日本時間 18:00(= 09:00Z)。その時刻までに分かっていた条件(ちょうどは含む)で、効き始めている行だけ。
        # 時刻は「秒までの Z 終わり」だけを時刻として読んで比べる。別の形(小数秒・時差つき)は読めない=知らなかった扱い(文字列で比べると先読みになる)。
        decision = parse_instant(day + "T09:00:00Z")
        if decision is None:
            raise Refused("DAY_UNREADABLE")
        rows = [r for r in result["terms"]
                if parse_instant(r.get("known_at")) is not None and parse_instant(r["known_at"]) <= decision
                and r["effective_from"] <= day]
        if not rows:
            raise Refused("TERMS_UNKNOWN")
        row = max(rows, key=lambda r: (r["effective_from"], r["known_at"]))
        if row.get("effective_to") is not None and day > row["effective_to"]:
            raise Refused("PRODUCT_ENDED")
        return row

    def send(self, product, symbol, quantity, day, client_id, side="BUY", held=None):
        if product == "CFD":
            row = self.usable_terms(symbol, day)
            try:
                minimum, step = int(row["min_order_qty"]), int(row["qty_step"])
            except (KeyError, ValueError):
                raise Refused("QUANTITY_RULE_UNKNOWN")
            if quantity < minimum or (quantity - minimum) % step:
                raise Refused("QUANTITY_NOT_ALLOWED")
            # 持っている CFD より多い売りは売建。売建できると条件が言う時だけ(言わない・条件付きなら断る)。
            if side == "SELL" and quantity > (held or 0) and row.get("short") != "GRANTED":
                raise Refused("SHORT_NOT_GRANTED")
            market = "JPCFD"
        else:
            market = "JP"
        return self.peer.call("orders.place", {
            "client_id": client_id, "instrument": {"market": market, "symbol": symbol}, "side": side,
            "quantity": str(quantity), "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"},
            "decision_day": day})

    def cancel(self, client_id):
        return self.peer.call("orders.cancel", {"client_id": client_id})

    @staticmethod
    def classify(declared_cfd, row):
        """保有の戻りの1行を、現物・CFD・種類不明に分ける。商品を宣言した提供元で、判別できない行は現物に数えない。"""
        instrument = row["instrument"]
        market, symbol = instrument.get("market"), instrument.get("symbol")
        if market == "JP" and instrument.get("x-sec_type") in (None, "STK"):
            return "SPOT", "JP_" + symbol
        if market == "JPCFD" and symbol in ("ZZ010", "ZZ020", "ZZ030", "ZZ040"):
            return "CFD", "JPCFD_" + symbol
        return "UNKNOWN_KIND", "%s_%s" % (market, symbol)


class Mismatch(Exception):
    pass


class Ledger:
    """台帳の参照(案): 銘柄 ID `<市場コード>_<symbol>` ごとの数量。本体の台帳そのものではない。"""

    def __init__(self, holdings):
        self.holdings = dict(holdings)

    def apply_own_fill(self, order_instrument, side, fill):
        """自分の注文(client_id が合う)の約定。戻りの instrument が自分の注文と違えば台帳に入れず止める。"""
        if fill["instrument"] != order_instrument:
            raise Mismatch("種類の食い違い")
        key = "%s_%s" % (order_instrument["market"], order_instrument["symbol"])
        sign = 1 if side == "BUY" else -1
        self.holdings[key] = self.holdings.get(key, 0) + sign * int(fill["quantity"])

    @staticmethod
    def outside(fills, own_client_ids):
        """自分の client_id に当たらない約定(人が画面で売買した物・提供元の強制決済)。台帳には足さず、別に知らせる。"""
        return [f for f in fills if f.get("client_id") not in own_client_ids]

    def differences(self, positions):
        """提供元の保有の行と台帳の差。キーは市場コード込みなので、CFD の差が現物の行に出ない。"""
        theirs = {}
        for row in positions:
            kind, key = Gate.classify(True, row)
            theirs[key] = theirs.get(key, 0) + int(row["quantity"])
        return {k: (self.holdings.get(k, 0), theirs.get(k, 0))
                for k in set(self.holdings) | set(theirs) if self.holdings.get(k, 0) != theirs.get(k, 0)}


def synth(env=None):
    base = {"SYNTH_CFD_TODAY": TODAY}
    base.update(env or {})
    return Peer([sys.executable, "-B", os.path.join(HERE, "provider.py")], base)


class Scenarios(unittest.TestCase):
    def setUp(self):
        self.peers = []

    def tearDown(self):
        for peer in self.peers:
            peer.close()

    def open(self, env=None):
        peer = synth(env)
        self.peers.append(peer)
        return peer, Gate(peer)

    def refused(self, gate, *args):
        with self.assertRaises(Refused) as caught:
            gate.send(*args)
        return caught.exception.reason

    def test_01_a_spot_order_is_taken_as_spot(self):
        peer, gate = self.open()
        reply = gate.send("SPOT", "ZZ010", 100, "2026-12-01", "c1")
        self.assertEqual(reply["result"]["instrument"], {"market": "JP", "symbol": "ZZ010"})

    def test_02_a_cfd_order_with_known_terms_is_taken_as_cfd(self):
        peer, gate = self.open()
        reply = gate.send("CFD", "ZZ010", 10, "2026-12-01", "c2")
        self.assertEqual(reply["result"]["instrument"], {"market": "JPCFD", "symbol": "ZZ010"})

    def test_03_a_quantity_the_terms_do_not_allow_never_becomes_a_spot_order(self):
        peer, gate = self.open()
        self.assertEqual(self.refused(gate, "CFD", "ZZ010", 5, "2026-12-01", "c3"), "QUANTITY_NOT_ALLOWED")
        self.assertEqual(peer.orders(), [])
        # 門を外して直接送っても、提供元が断る(現物へ落ちない)。
        raw = peer.call("orders.place", {"client_id": "c3b", "instrument": {"market": "JPCFD", "symbol": "ZZ010"},
                                         "side": "BUY", "quantity": "5", "decision_day": "2026-12-01"})
        self.assertEqual(raw["error"]["code"], "ORDER_NOT_ALLOWED")
        self.assertEqual(peer.orders(), [])

    def test_04_declared_product_without_terms_is_refused(self):
        peer, gate = self.open()
        self.assertEqual(self.refused(gate, "CFD", "ZZ030", 1, "2026-12-01", "c4"), "TERMS_UNKNOWN")
        self.assertEqual(peer.orders(), [])

    def test_05_terms_known_after_the_decision_day_are_not_used(self):
        peer, gate = self.open()
        # 4/1: 最低数量が2になる行(効くのは 3/1 から、提供元が知ったのは 4/15)はまだ知らない。前の行(最低1)で判断。
        gate.send("CFD", "ZZ010", 1, "2026-04-01", "c5a")
        # 4/20: その行を知っているので、最低2。数量1は断る。
        self.assertEqual(self.refused(gate, "CFD", "ZZ010", 1, "2026-04-20", "c5b"), "QUANTITY_NOT_ALLOWED")

    def test_06_no_new_order_after_the_product_ended(self):
        peer, gate = self.open()
        gate.send("CFD", "ZZ040", 1, "2026-09-30", "c6a")
        self.assertEqual(self.refused(gate, "CFD", "ZZ040", 1, "2026-10-15", "c6b"), "PRODUCT_ENDED")
        self.assertEqual(len(peer.orders()), 1)

    def test_07_an_old_provider_gets_nothing_and_refuses_the_market_anyway(self):
        old = Peer([sys.executable, "-B", MOCK], stage=2)
        self.peers.append(old)
        gate = Gate(old)
        self.assertEqual(self.refused(gate, "CFD", "9999", 1, "2026-12-01", "c7"), "NOT_DECLARED")
        self.assertEqual(old.orders(), [])
        # 門を外して直接送っても、旧い提供元は market が JP 以外を断る。
        raw = old.call("orders.place", {"client_id": "c7b", "instrument": {"market": "JPCFD", "symbol": "9999"},
                                        "side": "BUY", "quantity": "100",
                                        "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"}})
        self.assertEqual(raw["error"]["code"], "ORDER_NOT_ALLOWED")
        self.assertEqual(old.orders(), [])

    def test_08_an_old_host_sends_no_product_and_spot_still_works(self):
        peer, gate = self.open()
        raw = peer.call("orders.place", {"client_id": "c8", "instrument": {"market": "JP", "symbol": "ZZ020"},
                                         "side": "BUY", "quantity": "100"})
        self.assertEqual(raw["result"]["instrument"]["market"], "JP")

    def test_09_unknown_market_or_unknown_field_is_refused_not_read_as_spot(self):
        peer, gate = self.open()
        for number, instrument in enumerate((
                {"market": "JPFUT", "symbol": "ZZ010"},
                {"market": "JP", "symbol": "ZZ010", "product": "CFD"})):
            raw = peer.call("orders.place", {"client_id": "c9%d" % number, "instrument": instrument,
                                             "side": "BUY", "quantity": "100", "decision_day": "2026-12-01"})
            self.assertEqual(raw["error"]["code"], "ORDER_NOT_ALLOWED", instrument)
        self.assertEqual(peer.orders(), [])

    def test_10_14_spot_and_cfd_of_the_same_code_stay_separate_rows(self):
        peer, gate = self.open()
        rows = peer.call("account.positions")["result"]["positions"]
        kinds = sorted(gate.classify(True, row) for row in rows)
        self.assertEqual(kinds, [("CFD", "JPCFD_ZZ010"), ("SPOT", "JP_ZZ010")])

    def test_11_a_current_only_product_is_not_applied_to_a_past_day(self):
        peer, gate = self.open()
        self.assertEqual(self.refused(gate, "CFD", "ZZ020", 5, "2026-06-10", "c11a"), "CURRENT_ONLY_PAST")
        gate.send("CFD", "ZZ020", 5, TODAY, "c11b")
        self.assertEqual(len(peer.orders()), 1)

    def test_12_a_position_without_a_kind_is_not_added_to_spot(self):
        peer, gate = self.open({"SYNTH_CFD_LEGACY_RETURN": "1"})
        rows = peer.call("account.positions")["result"]["positions"]
        kinds = sorted(gate.classify(True, row) for row in rows)
        self.assertEqual(kinds, [("SPOT", "JP_ZZ010"), ("UNKNOWN_KIND", "JP_ZZ010")])
        spot = [kind for kind, _ in kinds if kind == "SPOT"]
        self.assertEqual(len(spot), 1, "種類の無い行を現物に足していない")

    def test_13_rows_with_an_unknown_product_or_market_are_reported_not_dropped(self):
        peer, gate = self.open({"SYNTH_CFD_ODD_RETURN": "1"})
        rows = peer.call("account.positions")["result"]["positions"]
        kinds = [gate.classify(True, row) for row in rows]
        self.assertEqual(len(kinds), len(rows), "捨てた行が無い")
        self.assertIn(("UNKNOWN_KIND", "JPCFD_ZZ999"), kinds)
        self.assertIn(("UNKNOWN_KIND", "JPFUT_ZZ010"), kinds)

    def test_15_a_later_correction_does_not_change_an_earlier_decision(self):
        peer, gate = self.open()
        # 4/1 の判断が使う行は、4/15 より後に知らされた行を足しても変わらない。
        before = gate.usable_terms("ZZ010", "2026-04-01")
        self.assertEqual(before["min_order_qty"], "1")
        after_known = gate.usable_terms("ZZ010", "2026-04-20")
        self.assertEqual(after_known["min_order_qty"], "2")
        self.assertEqual(gate.usable_terms("ZZ010", "2026-04-01")["min_order_qty"], "1")

    # ---- QV の指摘(往復): A〜E ----

    def test_a_a_fill_that_comes_back_as_spot_for_a_cfd_order_is_stopped(self):
        peer, gate = self.open({"SYNTH_CFD_MISMATCH_FILL": "1"})
        gate.send("CFD", "ZZ010", 10, "2026-12-01", "ca")
        peer.call("x-synth.fill", {"client_id": "ca"})
        fill = peer.call("fills.list")["result"]["fills"][0]
        ledger = Ledger({"JP_ZZ010": 100})
        with self.assertRaises(Mismatch):
            ledger.apply_own_fill({"market": "JPCFD", "symbol": "ZZ010"}, "BUY", fill)
        self.assertEqual(ledger.holdings, {"JP_ZZ010": 100}, "台帳に入れていない")

    def test_b_fills_without_our_client_id_are_not_added_to_spot(self):
        peer, gate = self.open({"SYNTH_CFD_EXTERNAL_FILLS": "1"})
        fills = peer.call("fills.list")["result"]["fills"]
        outside = Ledger.outside(fills, {"c-own"})
        self.assertEqual(len(outside), 2)
        ledger = Ledger({"JP_ZZ010": 100, "JPCFD_ZZ010": 10})
        self.assertEqual(ledger.holdings["JP_ZZ010"], 100, "外の約定を台帳に足していない")

    def test_c_selling_a_cfd_leaves_the_spot_row_alone(self):
        peer, gate = self.open()
        ledger = Ledger({"JP_ZZ010": 100, "JPCFD_ZZ010": 10})
        gate.send("CFD", "ZZ010", 10, "2026-12-01", "cc", side="SELL", held=10)
        peer.call("x-synth.fill", {"client_id": "cc"})
        fill = peer.call("fills.list")["result"]["fills"][0]
        ledger.apply_own_fill({"market": "JPCFD", "symbol": "ZZ010"}, "SELL", fill)
        self.assertEqual(ledger.holdings, {"JP_ZZ010": 100, "JPCFD_ZZ010": 0})
        # 持っている以上の売り(売建)は、条件が売建を認めると言わない限り断る。現物の数量は数えない。
        self.assertEqual(self.refused(gate, "CFD", "ZZ010", 20, "2026-12-01", "cc2", "SELL", 10), "SHORT_NOT_GRANTED")

    def test_d_cancelling_one_order_does_not_touch_the_same_code_in_the_other_product(self):
        peer, gate = self.open()
        gate.send("SPOT", "ZZ010", 100, "2026-12-01", "d-spot")
        gate.send("CFD", "ZZ010", 10, "2026-12-01", "d-cfd")
        self.assertEqual(gate.cancel("d-cfd")["result"]["state"], "CANCELLED")
        states = {o["client_id"]: o["state"] for o in peer.orders()}
        self.assertEqual(states, {"d-spot": "PENDING", "d-cfd": "CANCELLED"})

    def test_e_a_forced_liquidation_of_the_cfd_moves_only_the_cfd_row(self):
        peer, gate = self.open({"SYNTH_CFD_LIQUIDATED": "1"})
        ledger = Ledger({"JP_ZZ010": 100, "JPCFD_ZZ010": 10})
        rows = peer.call("account.positions")["result"]["positions"]
        self.assertEqual(ledger.differences(rows), {"JPCFD_ZZ010": (10, 0)})

    # ---- QV の指摘(PIT): G・H・J ----

    def test_g_terms_known_at_the_decision_time_count_and_one_second_later_do_not(self):
        peer, gate = self.open()
        # 判断の時刻 = 07-01 の日本時間 18:00 = 09:00:00Z。ZZ050 はちょうどその時刻に分かった(含む)、ZZ060 は1秒後(含まない)。
        self.assertEqual(gate.usable_terms("ZZ050", "2026-07-01")["min_order_qty"], "3")
        self.assertEqual(gate.usable_terms("ZZ060", "2026-07-01")["min_order_qty"], "1")

    def test_h_terms_that_start_after_the_decision_day_are_not_used(self):
        peer, gate = self.open()
        # ZZ010 の最初の条件は 01-05 から(01-02 に分かった)。01-03 の判断には、まだ効いていない。
        self.assertEqual(self.refused(gate, "CFD", "ZZ010", 1, "2026-01-03", "ch"), "TERMS_UNKNOWN")
        self.assertEqual(peer.orders(), [])

    def test_j_cfd_terms_change_day_by_day_unlike_the_stock_lot_of_the_last_day(self):
        peer, gate = self.open()
        # CFD の条件は、判断の日ごとに当てる(最低数量 1 → 2 → 10)。株の売買単位(K33)は最後の日の単位を全期間に当てる、別の決まり。
        got = [gate.usable_terms("ZZ010", day)["min_order_qty"] for day in ("2026-04-01", "2026-04-20", "2026-05-25", "2026-06-10")]
        self.assertEqual(got, ["1", "2", "2", "10"])

    # ---- 数量の刻み・時刻の書き方(レビューの指摘) ----

    def test_k_a_quantity_off_the_step_is_refused_by_the_gate_and_by_the_provider(self):
        peer, gate = self.open()
        # 6/10 の ZZ010 は最低10・刻み10。15 は最低を超えるが刻みに合わない(最低数量の検査だけでは通ってしまう)。
        self.assertEqual(self.refused(gate, "CFD", "ZZ010", 15, "2026-06-10", "k1"), "QUANTITY_NOT_ALLOWED")
        self.assertEqual(self.refused(gate, "CFD", "ZZ010", 9, "2026-06-10", "k2"), "QUANTITY_NOT_ALLOWED")
        raw = peer.call("orders.place", {"client_id": "k3", "instrument": {"market": "JPCFD", "symbol": "ZZ010"},
                                         "side": "BUY", "quantity": "15", "decision_day": "2026-06-10"})
        self.assertEqual(raw["error"]["code"], "ORDER_NOT_ALLOWED")
        self.assertEqual(raw["error"]["detail"]["reason"], "QUANTITY_NOT_ALLOWED")
        self.assertEqual(peer.orders(), [])
        # 刻みに合う 10 と 20 は通る。
        gate.send("CFD", "ZZ010", 10, "2026-06-10", "k4")
        gate.send("CFD", "ZZ010", 20, "2026-06-10", "k5")

    def test_l_known_at_is_read_as_a_time_and_other_spellings_are_not_used(self):
        # 提供元が時点で絞らず全部返しても(絞るのは受け取る側)、読めない書き方の行は使わない。
        peer, gate = self.open({"SYNTH_CFD_RAW_TERMS": "1"})
        # ZZ070: 09:00:00.5Z(判断の時刻の半秒後)。文字列で比べると 09:00:00Z より前に並び、先読みになる。
        # ZZ080: 09:00:00-05:00(= 14:00Z、判断の時刻より後)。文字列では前に並ぶ。どちらも新しい行(最低3)は使わず、前の行(最低1)になる。
        for symbol in ("ZZ070", "ZZ080"):
            self.assertEqual(gate.usable_terms(symbol, "2026-07-01")["min_order_qty"], "1", symbol)
        # 判断の時刻より前に分かったことが秒までの Z 終わりで読める行(ZZ050)は、これまでどおり使う。
        self.assertEqual(gate.usable_terms("ZZ050", "2026-07-01")["min_order_qty"], "3")
        # 提供元の側も同じ決まり(絞る側が文字列で比べない)。
        peer2, gate2 = self.open()
        for symbol in ("ZZ070", "ZZ080"):
            row = gate2.usable_terms(symbol, "2026-07-01")
            self.assertEqual(row["min_order_qty"], "1", symbol)
            answer = peer2.call("products.terms", {"underlying": {"market": "JP", "symbol": symbol}, "kind": "CFD", "at": "2026-07-01"})
            self.assertEqual([r["min_order_qty"] for r in answer["result"]["terms"]], ["1"], symbol)
            raw = peer2.call("orders.place", {"client_id": "l-" + symbol, "instrument": {"market": "JPCFD", "symbol": symbol},
                                              "side": "BUY", "quantity": "1", "decision_day": "2026-07-01"})
            self.assertNotIn("error", raw)  # 前の行(最低1)で通る。新しい行(最低3)は先読みなので使わない
            raw = peer2.call("orders.place", {"client_id": "l2-" + symbol, "instrument": {"market": "JPCFD", "symbol": symbol},
                                              "side": "BUY", "quantity": "3", "decision_day": "2026-06-30"})
            self.assertNotIn("error", raw)
        # 判断日が YYYY-MM-DD でなければ、読めないので断る。
        raw = peer2.call("orders.place", {"client_id": "l1", "instrument": {"market": "JPCFD", "symbol": "ZZ010"},
                                          "side": "BUY", "quantity": "1", "decision_day": "2026-07-01T00:00:00Z"})
        self.assertEqual(raw["error"]["code"], "INVALID_PARAMS")


if __name__ == "__main__":
    unittest.main(testRunner=unittest.TextTestRunner(stream=sys.stdout, verbosity=1))
