#!/usr/bin/env python3
"""自分のプロバイダーを作るための、いちばん小さいひな形(読み取りだけ)。

QRP が子プロセスとして起動し、標準入力・標準出力で1行に1つの JSON をやりとりする。
Python の標準ライブラリだけで動く。言語は自由で、同じやりとりができれば何で書いてもよい。

このまま動かすと、中身が空の口座(残高 0 円、保有なし)を1つ返す。
「★ここを書く」の3か所を、自分の証券会社や取引所の API を呼ぶ処理に置き換えれば、
QRP の画面に自分の口座が出る。

守ること(docs/spec/provider.md §2・§5):
  * 標準出力には JSON のメッセージだけを書く。ログは標準エラーへ。
  * 鍵・パスワード・口座番号・相場の値をログに書かない。
  * 標準入力が閉じたら(EOF)自分で終わる。
  * 金額・数量・価格は10進の文字列("1234.5")。JSON の数にしない。
  * 時刻は UTC の RFC 3339("2026-12-05T01:02:03Z")。
  * 取れなかった欄は省く。null や 0 で埋めない。
  * 失敗は必ず {"code", "message", "retryable", "needs_human"} で返す。
  * 注文(orders.place・orders.cancel)は受けない。このひな形は読み取りだけ。

確かめ方:
    python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-template/provider.py
"""

import json
import sys
import uuid
from datetime import datetime, timezone

NAME = "my-provider"   # provider.json の name と同じにする。
VERSION = "0.1.0"      # provider.json の version と同じ文字列にする(違うと QRP はつながない)。
PROTOCOL_MIN = (0, 1)  # このプロバイダーが話せる Provider Spec の版の範囲。
PROTOCOL_MAX = (0, 2)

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
    """保有。例: {"instrument": {"market": "JP", "symbol": "7203"}, "quantity": "100", "avg_price": "2500.5", "currency": "JPY"}"""
    return []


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
