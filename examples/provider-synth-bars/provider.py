#!/usr/bin/env python3
"""合成の日足(銘柄コード・日付・4本値・出来高・調整係数)を、系列(data.datasets/data.read)で渡すプロバイダーの見本(読み取りだけ)。

[examples/provider-series](../provider-series/README.md) と同じ作りです。違うのは、渡す物が「日足」である点だけです。
銘柄(entity=銘柄コード)・日(period)・値(fields)の1行が、J-Quants の `equities/bars/daily` の1行に当たります。
値はすべて作りもの(実在の銘柄・実データではない)で、`bars.json` に置いてあります。

取得元の側の物語(公表が遅れる・訂正される・同じ値を言い直す・価格を言わない日・出来高だけを言う日・出来高だけ/調整係数だけの訂正・公表の時刻が分からない過去分)を、
`bars.json` の16行に持たせてあります。取得元の「今」は環境変数 STORY_NOW(UTC の RFC 3339)で決められます(試験のための入口。
本物の取得元ではいりません)。

確かめ方:
    python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-synth-bars/provider.py
"""

import base64
import json
import os
import sys
import uuid
from datetime import datetime, timedelta, timezone

NAME = "synth-bars"   # provider.json の name と同じにする。
VERSION = "0.1.0"      # provider.json の version と同じ文字列にする(違うと QRP はつながない)。
PROTOCOL_MIN = (0, 1)  # このプロバイダーが話せる Provider Spec の版の範囲。
PROTOCOL_MAX = (0, 2)  # hello で話す版は 0.1〜0.2 のまま。spec.data は版の番号によらず読まれる(provider.md §3.4)

STARTED_AT = datetime.now(timezone.utc)
INSTANCE = "i-" + uuid.uuid4().hex[:8]


def now():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def log(text):
    """人が読むログ。標準エラーへ。秘密と相場の値は書かない。"""
    print(text, file=sys.stderr, flush=True)


class Refusal(Exception):
    """QRP へ返す失敗。retryable(待てば直るか)と needs_human(人の操作が要るか)は必ず決める。"""

    def __init__(self, code, message, retryable=False, needs_human=False, detail=None):
        super().__init__(message)
        self.error = {"code": code, "message": message, "retryable": retryable, "needs_human": needs_human}
        if detail is not None:
            self.error["detail"] = detail


# ---------------------------------------------------------------------------
# ★ここを書く: 自分の会社の API を呼んで、下の形に直して返す。
#   つながらない時は raise Refusal("CONNECT", "…", retryable=True)、
#   ログインし直しが要る時は raise Refusal("AUTH_REQUIRED", "…", needs_human=True)。
#   秘密(API キーなど)は secrets に入っている(provider.json の params で kind: "secret" と宣言したもの)。
# ---------------------------------------------------------------------------

def read_accounts(secrets):
    """見える口座の一覧。env は REAL / PAPER / SIMULATED / UNKNOWN のどれかを事実で書く。"""
    return [{"account": "demo-0001", "label": "ひな形の口座", "env": "SIMULATED",
             "currencies": ["JPY"], "base_currency": "JPY"}]


def read_balance(secrets, account):
    """通貨ごとの残高。cash は必須。取れない欄は省き、理由を unavailable に書く。"""
    return [{"currency": "JPY", "cash": "0", "unavailable": {"buying_power": "NOT_SUPPORTED"}}]


def read_positions(secrets, account):
    """保有。例: {"instrument": {"market": "JP", "symbol": "ZZ01"}, "quantity": "100", "avg_price": "2500.5", "currency": "JPY"}"""
    return []


# ---------------------------------------------------------------------------
# 系列の見本: 合成の日足。`bars.json` の行を「取得元が公表した順」の列として持つ。値はすべて作りもの。
# 取得元の「今」は環境変数 STORY_NOW(UTC の RFC 3339)。無ければ本当の今(=全部公表した後)。
# ---------------------------------------------------------------------------

JST = timezone(timedelta(hours=9))
DATASET = "equities.bars.d1"
# 値の欄。bars.json の値が null の欄は、行から省く(言われていない値は入れない。provider.md §4.8)。
VALUE_FIELDS = ["open", "high", "low", "close", "volume", "adjustment_factor"]


def load_source():
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "bars.json")
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)["rows"]


SOURCE = load_source()


def jst(text):
    return datetime.strptime(text, "%Y-%m-%d %H:%M").replace(tzinfo=JST).astimezone(timezone.utc)


def source_now():
    text = os.environ.get("STORY_NOW")
    if not text:
        return datetime.now(timezone.utc)
    return datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)


def read_data(params):
    """data.read(provider.md §4.8)。cursor は「もう返した行の数」。公表した順に、続きだけを返す。
    `period_from`・`period_to`(`period_from <= period < period_to`)と `entities` を付けた時は、その範囲の行を
    `period` の昇順で返す(同じ `period` の中は公表の順。後のほうが新しい)。範囲で絞るだけで、値は変えない
    (`pit_check.py` の C2・C3 が、範囲を変えても値が変わらないことを確かめる)。"""
    if params.get("dataset") != DATASET:
        raise Refusal("NOT_SUPPORTED", "宣言していない dataset です")
    first = 0
    if params.get("cursor") is not None:
        try:
            first = int(base64.b64decode(params["cursor"], validate=True).decode())
        except ValueError:
            first = -1
        if first < 0:
            raise Refusal("INVALID_PARAMS", "cursor は前の答えの next_cursor です")
    bounds = {}
    for name in ("period_from", "period_to"):
        if params.get(name) is not None:
            try:
                bounds[name] = datetime.strptime(params[name], "%Y-%m-%d").strftime("%Y-%m-%d")
            except (ValueError, TypeError):
                raise Refusal("INVALID_PARAMS", "%s は YYYY-MM-DD です" % name)
    entities = params.get("entities")
    if entities is not None and not (isinstance(entities, list) and all(isinstance(e, str) for e in entities)):
        raise Refusal("INVALID_PARAMS", "entities は文字列の配列です")
    now_utc = source_now()
    known = 0
    for source in SOURCE:
        published = source["published_jst"]
        if published is not None and jst(published) > now_utc:
            break
        known += 1
    rows = []
    for index in range(min(first, known), known):
        source = SOURCE[index]
        published = source["published_jst"]
        fields = {name: source[name] for name in VALUE_FIELDS if source[name] is not None}
        row = {"entity": source["code"], "period": source["date"], "fields": fields,
               "source_ref": "bars:%s" % source["ref"]}
        if published is not None:
            row["published_at"] = jst(published).strftime("%Y-%m-%dT%H:%M:%SZ")
        if entities is not None and row["entity"] not in entities:
            continue
        if "period_from" in bounds and row["period"] < bounds["period_from"]:
            continue
        if "period_to" in bounds and row["period"] >= bounds["period_to"]:
            continue
        rows.append(row)
    if bounds:
        rows.sort(key=lambda row: row["period"])  # 並べ替えは安定: 同じ period は公表の順のまま
    return {"rows": rows, "next_cursor": base64.b64encode(str(known).encode()).decode(), "complete": True}


# ---------------------------------------------------------------------------
# ここから下は、たいていそのままでよい。
# ---------------------------------------------------------------------------

def spec():
    """能力の宣言。できることだけを書く(書いていない機能を QRP は呼ばない)。"""
    return {
        "provider": {"name": NAME, "version": VERSION},
        "protocol": {"min": "%d.%d" % PROTOCOL_MIN, "max": "%d.%d" % PROTOCOL_MAX},
        "kind": "external",
        "execution": "API",
        "connection": {"always_on": False},
        "limits": {"session_idle_s": 600},
        "features": {
            "accounts.list": {},
            "account.balance": {"fields": ["cash"], "source": "auto"},
            "account.positions": {"source": "auto"},
            "orders.list": {},
            "fills.list": {"cursor": "opaque"},
        },
        "markets": {},
        "rules": {"ruleset": "RATE"},
        "data": {"datasets": [{
            "id": DATASET, "shape": "series", "schema_version": 1,
            "title": "合成の日足", "description": "架空の銘柄の日足(見本用。何の事実も表さない)",
            "entity": {"kind": "instrument", "class": "EQUITY", "scheme": "JP_CODE"},
            "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
            "fields": [
                {"name": "open", "type": "decimal", "unit": "jpy", "description": "始値(合成)"},
                {"name": "high", "type": "decimal", "unit": "jpy", "description": "高値(合成)"},
                {"name": "low", "type": "decimal", "unit": "jpy", "description": "安値(合成)"},
                {"name": "close", "type": "decimal", "unit": "jpy", "description": "終値(合成)"},
                {"name": "volume", "type": "decimal", "unit": "shares", "description": "出来高(合成)"},
                {"name": "adjustment_factor", "type": "decimal", "unit": "ratio", "description": "調整係数(合成)"},
            ],
            "publication": {"stamped": True, "availability": "instant"},
            "storage": {"sealed": False}, "schedule": {"daily": True},
            "history_from": "2026-02-27", "access": "GRANTED", "rate_limit": "1/s", "terms": {"storable": "YES"},
        }]},
        # 相場を配らないので、規約の宣言は「分からない」のまま。相場を足す時は読んだ条項を source に書く(§9)。
        "terms": {"compute_ok": "UNKNOWN", "storable": "UNKNOWN", "redistribute": "NO", "source": []},
    }


def version_of(text):
    major, minor = text.split(".")
    return int(major), int(minor)


class Provider:
    def __init__(self):
        self.greeted = False
        self.secrets = {}

    def hello(self, params):
        try:
            wanted = params["protocol"]
            low, high = version_of(wanted["min"]), version_of(wanted["max"])
        except (KeyError, ValueError, AttributeError, TypeError):
            raise Refusal("INVALID_PARAMS", "hello.params.protocol は {min, max} です")
        ours = {"min": "%d.%d" % PROTOCOL_MIN, "max": "%d.%d" % PROTOCOL_MAX}
        # 同じ MAJOR の中で、両方が話せるいちばん新しい MINOR を使う。
        best = min(high, PROTOCOL_MAX)
        if best < max(low, PROTOCOL_MIN) or best[0] != PROTOCOL_MAX[0]:
            raise Refusal("PROTOCOL_MISMATCH", "話せる版が重なりません", detail={"provider": ours})
        self.secrets = params.get("secrets") or {}
        self.greeted = True
        return {"protocol": "%d.%d" % best, "provider": {"name": NAME, "version": VERSION},
                "epoch": "e-" + INSTANCE,
                "instance": {"id": INSTANCE, "started_at": STARTED_AT.strftime("%Y-%m-%dT%H:%M:%SZ")},
                "now": now()}

    def account_of(self, params):
        """account の指定。省略は、口座が1つならその口座。"""
        accounts = [row["account"] for row in read_accounts(self.secrets)]
        asked = (params or {}).get("account")
        if asked is None:
            if len(accounts) != 1:
                raise Refusal("ACCOUNT_AMBIGUOUS", "口座が複数あります。account を指定してください")
            return accounts[0]
        if asked not in accounts:
            raise Refusal("INVALID_PARAMS", "その口座はありません")
        return asked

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
            return {"accounts": read_accounts(self.secrets), "as_of": now()}
        if method == "account.balance":
            return {"balances": read_balance(self.secrets, self.account_of(params)), "as_of": now(), "method": "auto"}
        if method == "account.positions":
            return {"positions": read_positions(self.secrets, self.account_of(params)), "as_of": now()}
        if method == "orders.list":
            return {"orders": [], "as_of": now()}
        if method == "fills.list":
            return {"fills": []}
        if method == "data.read":
            return read_data(params or {})
        if method in ("subscribe", "unsubscribe"):
            # 通知は出さない: 頼まれた購読は全部断る(理由つき)。
            topics = (params or {}).get("topics") or []
            return {"granted": [], "denied": [{"topic": t.get("topic"), "reason": "NOT_SUPPORTED"} for t in topics]}
        if method in ("orders.place", "orders.cancel", "orders.amend"):
            # 読み取りだけ。どの段階で頼まれても注文は受けない。
            raise Refusal("READ_ONLY_STAGE", "このプロバイダーは読み取りだけです")
        raise Refusal("METHOD_NOT_FOUND", "知らないメソッドです: %s" % method)


def utf8_stdio():
    """標準入出力を UTF-8 にする(必須)。規格のメッセージは UTF-8 の1行(Provider Spec §2.1)だが、
    Python は端末でない標準入出力をその機械の既定の文字コードで開く(日本語の Windows では cp932)。
    そのままだと、日本語を含む行を QRP が読めず、接続が始まらない。改行も "\n" のままにする。"""
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stderr.reconfigure(encoding="utf-8", errors="backslashreplace")


def main():
    utf8_stdio()
    provider = Provider()
    log("%s %s を始めました" % (NAME, VERSION))
    for line in sys.stdin:  # 標準入力が閉じたらループを抜けて終わる。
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
        except Exception as error:  # 中の誤りも、決まった形の失敗で返す(例外の文に秘密が混じらないよう型の名前だけ)。
            log("内部の誤り: %s" % type(error).__name__)
            reply = {"id": request_id, "error": {"code": "INTERNAL", "message": "内部の誤りです",
                                                  "retryable": False, "needs_human": False}}
        sys.stdout.write(json.dumps(reply, ensure_ascii=False) + "\n")
        sys.stdout.flush()  # 1行ずつすぐ送る。溜めない。
        if method == "shutdown":
            break


if __name__ == "__main__":
    main()
