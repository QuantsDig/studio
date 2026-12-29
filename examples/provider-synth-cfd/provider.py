#!/usr/bin/env python3
"""同じ原資産の現物と CFD を、別の市場コード(JP と JPCFD)で持つ、合成の提供元(案を試すための物)。

何も確定していません。Provider Spec(docs/spec/provider.md)の決まりを足す物ではなく、「現物と CFD を分けて持つ形」を
試すための作りものです。値・条件・銘柄はすべて合成(実在の商品・実データではない)で、`terms.json` に置いてあります。

形の案(試す物):
  * 現物 = `instrument: {"market": "JP", "symbol": "ZZ010"}`。CFD = `{"market": "JPCFD", "symbol": "ZZ010"}`。
    symbol は原資産のコードのまま。区別は market の値で行い、`instrument` に任意の欄は足さない(知らない相手が読み飛ばすため)。
  * CFD を扱う提供元は `spec.markets.JPCFD` に書く。書いていない提供元へ、CFD の注文を送ってはいけない(送る側の門)。
  * 条件は銘柄ごと・時点ごとに違うので、読むだけのメソッド `products.terms` で渡す。各行に `effective_from`(効き始める日)・
    `effective_to`(任意)・`known_at`(提供元がその条件を知った時刻)。`history` が `CURRENT_ONLY` の銘柄は、今の条件しか言えない。
  * 分からない項目は行から省く。書いていない条件を、この提供元は補わない。
  * 知らない市場・知らない欄を持つ注文は、現物へ置き換えず `ORDER_NOT_ALLOWED` で断る。

今日の日付は環境変数 SYNTH_CFD_TODAY(YYYY-MM-DD。試験のための入口)。環境変数 SYNTH_CFD_LEGACY_RETURN=1 の時は、
CFD の保有を市場コード JP のまま `x-sec_type: "CFD"` を付けて返す(旧い作りの提供元の見え方を試すため)。
環境変数 SYNTH_CFD_ODD_RETURN=1 の時は、知らない商品番号・知らない市場コードの行も返す(戻りの行の扱いを試すため)。
ほかの試験の入口: SYNTH_CFD_MISMATCH_FILL=1(約定の instrument を現物で返す)、SYNTH_CFD_EXTERNAL_FILLS=1(client_id の無い約定と強制決済の約定)、
SYNTH_CFD_LIQUIDATED=1(CFD の保有が消えて戻る)、SYNTH_CFD_RAW_TERMS=1(条件を時点で絞らず全部返す)、メソッド x-synth.fill(注文を約定させる)。

試験: python3 examples/provider-synth-cfd/cfd_scenarios_test.py
"""

import json
import os
import re
import sys
import uuid
from datetime import datetime, timezone

NAME = "synth-cfd"     # provider.json の name と同じにする。
VERSION = "0.1.0"      # provider.json の version と同じ文字列にする(違うと QRP はつながない)。
PROTOCOL_MIN = (0, 1)
PROTOCOL_MAX = (0, 2)

SPOT_MARKET = "JP"
CFD_MARKET = "JPCFD"
SPOT_MIN_UNIT = 100

STARTED_AT = datetime.now(timezone.utc)
INSTANCE = "i-" + uuid.uuid4().hex[:8]


def now():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def today():
    return os.environ.get("SYNTH_CFD_TODAY") or datetime.now(timezone.utc).strftime("%Y-%m-%d")


def log(text):
    print(text, file=sys.stderr, flush=True)


class Refusal(Exception):
    def __init__(self, code, message, retryable=False, needs_human=False, detail=None):
        super().__init__(message)
        self.error = {"code": code, "message": message, "retryable": retryable, "needs_human": needs_human}
        if detail is not None:
            self.error["detail"] = detail


def load_terms():
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "terms.json")
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)["instruments"]


INSTRUMENTS = load_terms()


DECISION_TIME = "T09:00:00Z"  # 判断の時刻 = 日本時間 18:00(式が使える値の時刻と同じ。docs/spec/time.md の「18:00 JST」)

# 時刻は「秒までの Z 終わり」の1つの形だけを読む。小数秒・+09:00 などの別の形は、文字列で比べると先読みになり得る(例: 09:00:00.5Z は
# 文字列では 09:00:00Z より前に並ぶ)ので、読めない物は「知らなかった」扱いにして使わない(条件不明なら断る)。
INSTANT = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
DAY = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def parse_instant(text):
    if not isinstance(text, str) or not INSTANT.match(text):
        return None
    try:
        return datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
    except ValueError:
        return None


def decision_instant(day):
    """判断日 day の判断の時刻(日本時間 18:00 = 09:00:00Z)。day が YYYY-MM-DD でなければ None。"""
    if not isinstance(day, str) or not DAY.match(day):
        return None
    return parse_instant(day + DECISION_TIME)


def known_on(row, day):
    """判断日 day の判断の時刻までに、提供元が知っていた条件か(known_at <= その時刻。ちょうどは含む)。読めない時刻・日付は「知らなかった」。"""
    known, decision = parse_instant(row.get("known_at")), decision_instant(day)
    return known is not None and decision is not None and known <= decision


def terms_at(symbol, day):
    """判断日 day に使える条件(知っていた・効いていた最新の1行)と、使えない理由。
    返す: (行, None) か (None, 理由コード)。理由コード: TERMS_UNKNOWN(知っていた条件が無い)・PRODUCT_ENDED(取扱が終わった)。"""
    entry = INSTRUMENTS.get(symbol)
    if entry is None:
        return None, "TERMS_UNKNOWN"
    usable = [r for r in entry["rows"] if known_on(r, day) and r["effective_from"] <= day]
    if not usable:
        return None, "TERMS_UNKNOWN"
    row = max(usable, key=lambda r: (r["effective_from"], r["known_at"]))
    if row.get("effective_to") is not None and day > row["effective_to"]:
        return None, "PRODUCT_ENDED"
    return row, None


def check_quantity(row, quantity):
    """数量が、条件の最低数量と刻みに合うか。条件に書いていない項目は、補わずに断る。"""
    try:
        minimum, step = int(row["min_order_qty"]), int(row["qty_step"])
    except (KeyError, ValueError, TypeError):
        return "QUANTITY_RULE_UNKNOWN"
    if quantity < minimum or (quantity - minimum) % step:
        return "QUANTITY_NOT_ALLOWED"
    return None


def spec():
    return {
        "provider": {"name": NAME, "version": VERSION},
        "protocol": {"min": "%d.%d" % PROTOCOL_MIN, "max": "%d.%d" % PROTOCOL_MAX},
        "kind": "external",
        "execution": "SIMULATED",
        "connection": {"always_on": False},
        "limits": {"session_idle_s": 600},
        "features": {
            "accounts.list": {},
            "account.balance": {"fields": ["cash"], "source": "auto"},
            "account.positions": {"source": "auto"},
            "orders.list": {},
            "orders.cancel": {},
            "fills.list": {"cursor": "opaque"},
            "orders.place": {
                "order_types": [{"kind": "MARKET", "session": "OPEN", "valid": ["DAY"]}],
                "amend": False, "idempotency": "client_id", "min_unit": SPOT_MIN_UNIT, "odd_lot": False,
                "partial_fills": False,
            },
        },
        "markets": {
            SPOT_MARKET: {
                "orders.place": {"access": "GRANTED", "min_unit": SPOT_MIN_UNIT, "odd_lot": False},
            },
            # 現物と別の市場コード。条件(最低数量・刻みなど)は銘柄ごと・時点ごとなので、ここには書かず products.terms で渡す。
            CFD_MARKET: {
                "orders.place": {"access": "GRANTED", "x-synthetic": True},
                "x-products.terms": {"access": "GRANTED", "kinds": ["CFD"], "underlying_market": SPOT_MARKET},
            },
        },
        "rules": {"ruleset": "RATE"},
        "terms": {"compute_ok": "UNKNOWN", "storable": "UNKNOWN", "redistribute": "NO", "source": []},
    }


def version_of(text):
    major, minor = text.split(".")
    return int(major), int(minor)


class Provider:
    def __init__(self):
        self.greeted = False
        self.orders = {}
        self.fills = []

    def hello(self, params):
        try:
            wanted = params["protocol"]
            low, high = version_of(wanted["min"]), version_of(wanted["max"])
        except (KeyError, ValueError, AttributeError, TypeError):
            raise Refusal("INVALID_PARAMS", "hello.params.protocol は {min, max} です")
        best = min(high, PROTOCOL_MAX)
        if best < max(low, PROTOCOL_MIN) or best[0] != PROTOCOL_MAX[0]:
            raise Refusal("PROTOCOL_MISMATCH", "話せる版が重なりません")
        self.greeted = True
        return {"protocol": "%d.%d" % best, "provider": {"name": NAME, "version": VERSION},
                "epoch": "e-" + INSTANCE,
                "instance": {"id": INSTANCE, "started_at": STARTED_AT.strftime("%Y-%m-%dT%H:%M:%SZ")},
                "now": now()}

    def place(self, params):
        """注文を受ける(どこにも送らない)。現物か CFD かは instrument.market で決まる。知らない市場・知らない欄は断る。"""
        client_id = params.get("client_id")
        if not isinstance(client_id, str) or not client_id:
            raise Refusal("INVALID_PARAMS", "client_id が要ります")
        if client_id in self.orders:
            return self.orders[client_id]
        instrument = params.get("instrument") or {}
        market, symbol = instrument.get("market"), str(instrument.get("symbol", ""))
        extra = sorted(set(instrument) - {"market", "symbol"})
        if extra:
            # 知らない欄を読み飛ばして、現物の注文として受けることはしない。
            raise Refusal("ORDER_NOT_ALLOWED", "instrument の知らない欄があります: %s" % ",".join(extra))
        if market not in (SPOT_MARKET, CFD_MARKET):
            raise Refusal("ORDER_NOT_ALLOWED", "market は %s か %s だけです" % (SPOT_MARKET, CFD_MARKET))
        if symbol not in INSTRUMENTS:
            raise Refusal("ORDER_NOT_ALLOWED", "知らない銘柄です")
        if params.get("side") not in ("BUY", "SELL"):
            raise Refusal("INVALID_PARAMS", "side は BUY か SELL")
        try:
            quantity = int(params.get("quantity"))
        except (TypeError, ValueError):
            raise Refusal("INVALID_PARAMS", "quantity は整数の文字列")
        if quantity <= 0:
            raise Refusal("INVALID_PARAMS", "quantity は正の数")
        day = params.get("decision_day")
        if market == SPOT_MARKET:
            if quantity % SPOT_MIN_UNIT:
                raise Refusal("ORDER_NOT_ALLOWED", "数量は %d の倍数" % SPOT_MIN_UNIT)
        else:
            if decision_instant(day) is None:
                raise Refusal("INVALID_PARAMS", "CFD の注文は decision_day(YYYY-MM-DD)が要ります")
            row, reason = terms_at(symbol, day)
            if row is None:
                raise Refusal("ORDER_NOT_ALLOWED", "その日に使える条件がありません", detail={"reason": reason})
            reason = check_quantity(row, quantity)
            if reason:
                raise Refusal("ORDER_NOT_ALLOWED", "数量が条件に合いません", detail={"reason": reason})
        order = {"client_id": client_id, "broker_order_id": "S%04d" % (len(self.orders) + 1),
                 "instrument": {"market": market, "symbol": symbol}, "side": params["side"],
                 "quantity": str(quantity), "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"},
                 "state": "PENDING", "filled_quantity": "0", "updated_at": now()}
        self.orders[client_id] = order
        return order

    def cancel(self, params):
        """取り消しは client_id で指す(同じ原資産の現物と CFD の注文があっても、別の注文に当たらない)。"""
        order = self.orders.get(params.get("client_id"))
        if order is None:
            raise Refusal("INVALID_PARAMS", "その client_id の注文はありません")
        if order["state"] != "PENDING":
            raise Refusal("CANCEL_NOT_ALLOWED", "取り消せない状態です")
        order["state"] = "CANCELLED"
        order["updated_at"] = now()
        return order

    def synth_fill(self, params):
        """試験のための入口 x-synth.fill: 注文を約定させる。SYNTH_CFD_MISMATCH_FILL=1 の時は、約定の instrument を現物(JP)で返す。"""
        order = self.orders[params["client_id"]]
        order["state"], order["filled_quantity"] = "FILLED", order["quantity"]
        instrument = dict(order["instrument"])
        if os.environ.get("SYNTH_CFD_MISMATCH_FILL") == "1":
            instrument["market"] = SPOT_MARKET
        self.fills.append({"fill_id": "F%04d" % (len(self.fills) + 1), "broker_order_id": order["broker_order_id"],
                           "client_id": order["client_id"], "instrument": instrument, "side": order["side"],
                           "quantity": order["quantity"], "price": "100", "fee": "0", "at": now()})
        return order

    def all_fills(self):
        rows = list(self.fills)
        if os.environ.get("SYNTH_CFD_EXTERNAL_FILLS") == "1":
            # client_id の無い約定(提供元の画面で人が売買した CFD)と、提供元の側の強制決済。
            rows.append({"fill_id": "X0001", "broker_order_id": "X1", "instrument": {"market": CFD_MARKET, "symbol": "ZZ010"},
                         "side": "BUY", "quantity": "3", "price": "100", "at": now()})
            rows.append({"fill_id": "X0002", "broker_order_id": "X2", "instrument": {"market": CFD_MARKET, "symbol": "ZZ010"},
                         "side": "SELL", "quantity": "10", "price": "100", "at": now(), "x-reason": "LIQUIDATION"})
        return rows

    def positions(self):
        """合成の保有。CFD は市場コード JPCFD で返す。LEGACY_RETURN の時は、旧い作りのように JP のまま x-sec_type で言う。"""
        rows = [{"instrument": {"market": SPOT_MARKET, "symbol": "ZZ010"}, "quantity": "100", "currency": "JPY"}]
        if os.environ.get("SYNTH_CFD_LIQUIDATED") == "1":
            pass  # 提供元の側の強制決済で、CFD の保有が消えて戻る
        elif os.environ.get("SYNTH_CFD_LEGACY_RETURN") == "1":
            rows.append({"instrument": {"market": SPOT_MARKET, "symbol": "ZZ010", "x-sec_type": "CFD"},
                         "quantity": "10", "currency": "JPY"})
        else:
            rows.append({"instrument": {"market": CFD_MARKET, "symbol": "ZZ010"}, "quantity": "10", "currency": "JPY"})
        if os.environ.get("SYNTH_CFD_ODD_RETURN") == "1":
            rows.append({"instrument": {"market": CFD_MARKET, "symbol": "ZZ999"}, "quantity": "1", "currency": "JPY"})
            rows.append({"instrument": {"market": "JPFUT", "symbol": "ZZ010"}, "quantity": "1", "currency": "JPY"})
        return rows

    def terms(self, params):
        """products.terms: 銘柄ごとの条件を、時点つきで返す。at の日までに知っていた行だけ(CURRENT_ONLY の銘柄は今の行だけ)。"""
        underlying = params.get("underlying") or {}
        if underlying.get("market") != SPOT_MARKET or params.get("kind") != "CFD":
            raise Refusal("INVALID_PARAMS", "underlying は JP の銘柄、kind は CFD です")
        symbol = underlying.get("symbol")
        entry = INSTRUMENTS.get(symbol)
        if entry is None:
            raise Refusal("INVALID_PARAMS", "知らない銘柄です")
        at = params.get("at") or today()
        if decision_instant(at) is None:
            raise Refusal("INVALID_PARAMS", "at は YYYY-MM-DD です")
        rows = [r for r in entry["rows"] if known_on(r, at)]
        if os.environ.get("SYNTH_CFD_RAW_TERMS") == "1":
            rows = list(entry["rows"])  # 時点で絞らず全部返す提供元(受け取る側が自分で絞る)
        if entry["history"] == "CURRENT_ONLY":
            # 今の条件しか言えない提供元は、過去の日付を頼まれても今の行を返す(それを過去に当てるのは頼んだ側の誤り)。
            rows = [r for r in entry["rows"] if known_on(r, today())]
        return {"product": {"kind": "CFD", "id": "synth-cfd:%s" % symbol,
                            "underlying": {"market": SPOT_MARKET, "symbol": symbol}},
                "terms": rows, "history": entry["history"], "as_of": now()}

    def handle(self, method, params):
        if method == "hello":
            return self.hello(params or {})
        if not self.greeted:
            raise Refusal("INVALID_PARAMS", "最初に hello を送ってください")
        if method == "spec":
            return spec()
        if method == "ping":
            return {"at": now()}
        if method == "shutdown":
            return {}
        if method == "accounts.list":
            return {"accounts": [{"account": "synth-0001", "env": "SIMULATED", "currencies": ["JPY"],
                                  "base_currency": "JPY"}], "as_of": now()}
        if method == "account.balance":
            return {"balances": [{"currency": "JPY", "cash": "0"}], "as_of": now(), "method": "auto"}
        if method == "account.positions":
            return {"positions": self.positions(), "as_of": now()}
        if method == "orders.place":
            return self.place(params or {})
        if method == "orders.list":
            return {"orders": list(self.orders.values()), "as_of": now()}
        if method == "orders.cancel":
            return self.cancel(params or {})
        if method == "fills.list":
            return {"fills": self.all_fills()}
        if method == "x-synth.fill":
            return self.synth_fill(params or {})
        if method == "products.terms":
            return self.terms(params or {})
        raise Refusal("METHOD_NOT_FOUND", "知らないメソッドです: %s" % method)


def utf8_stdio():
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stderr.reconfigure(encoding="utf-8", errors="backslashreplace")


def main():
    utf8_stdio()
    provider = Provider()
    log("%s %s を始めました" % (NAME, VERSION))
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
            request_id, method = request["id"], request["method"]
        except (ValueError, KeyError, TypeError):
            log("読めない行を無視しました")
            continue
        try:
            reply = {"id": request_id, "result": provider.handle(method, request.get("params"))}
        except Refusal as refusal:
            reply = {"id": request_id, "error": refusal.error}
        except Exception as error:
            log("内部の誤り: %s" % type(error).__name__)
            reply = {"id": request_id, "error": {"code": "INTERNAL", "message": "内部の誤りです",
                                                  "retryable": False, "needs_human": False}}
        sys.stdout.write(json.dumps(reply, ensure_ascii=False) + "\n")
        sys.stdout.flush()
        if method == "shutdown":
            break


if __name__ == "__main__":
    main()
