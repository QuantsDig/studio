#!/usr/bin/env python3
"""The smallest template for building your own provider (read-only). 自分のプロバイダーを作るための、いちばん小さいひな形(読み取りだけ)。

English (the Japanese text follows; each comment below has an English line next to it):
QuantsDig starts this as a child process and exchanges one JSON message per line over standard input and output.
It runs on the Python standard library alone. The language is free: anything that exchanges the same messages will do.
As it is, it returns one empty account (balance 0 yen, no holdings). Replace the three places marked "★ここを書く"
("write here") with code that calls your broker's or exchange's API, and your account shows on the screen.
Rules (docs/spec/provider.en.md sections 2 and 5):
  * Write only JSON messages to standard output. Logs go to standard error.
  * Never write keys, passwords, account numbers or market values to a log.
  * End by yourself when standard input is closed (EOF).
  * Amounts, quantities and prices are decimal strings ("1234.5"), never JSON numbers.
  * Times are UTC RFC 3339 ("2026-12-05T01:02:03Z").
  * Leave out a field you could not get. Do not fill it with null or 0.
  * A failure is always returned as {"code", "message", "retryable", "needs_human"}.
  * It does not accept orders (orders.place, orders.cancel). This template is read-only.
How to check it: see the command under 確かめ方 below (conformance.py --readonly; add --lang en for English output).

日本語:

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

NAME = "my-provider"   # Same as "name" in provider.json. / provider.json の name と同じにする。
VERSION = "0.1.0"      # Same string as "version" in provider.json (if they differ, QuantsDig does not connect). / provider.json の version と同じ文字列にする(違うと QRP はつながない)。
PROTOCOL_MIN = (0, 1)  # The range of Provider Spec versions this provider speaks. / このプロバイダーが話せる Provider Spec の版の範囲。
PROTOCOL_MAX = (0, 2)

STARTED_AT = datetime.now(timezone.utc)
INSTANCE = "i-" + uuid.uuid4().hex[:8]


def now():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def log(text):
    """A log line for people, to standard error. Never write secrets or market values. / 人が読むログ。標準エラーへ。秘密と相場の値は書かない。"""
    print(text, file=sys.stderr, flush=True)


class Refusal(Exception):
    """A failure to return to QuantsDig. Always decide retryable (will waiting fix it?) and needs_human (does a person have to act?).
    QRP へ返す失敗。retryable(待てば直るか)と needs_human(人の操作が要るか)は必ず決める。"""

    def __init__(self, code, message, retryable=False, needs_human=False, detail=None):
        super().__init__(message)
        self.error = {"code": code, "message": message, "retryable": retryable, "needs_human": needs_human}
        if detail is not None:
            self.error["detail"] = detail


# ---------------------------------------------------------------------------
# ★ここを書く (WRITE HERE): call your company's API and return the result in the shapes below.
#   If it cannot connect: raise Refusal("CONNECT", "…", retryable=True). If a new login is needed: raise Refusal("AUTH_REQUIRED", "…", needs_human=True).
#   Secrets (API keys and so on) are in `secrets` (what you declared with kind: "secret" in params of provider.json).
# 自分の会社の API を呼んで、下の形に直して返す。
#   つながらない時は raise Refusal("CONNECT", "…", retryable=True)、
#   ログインし直しが要る時は raise Refusal("AUTH_REQUIRED", "…", needs_human=True)。
#   秘密(API キーなど)は secrets に入っている(provider.json の params で kind: "secret" と宣言したもの)。
# ---------------------------------------------------------------------------

def read_accounts(secrets):
    """The accounts that can be seen. Write env as a fact: one of REAL / PAPER / SIMULATED / UNKNOWN.
    見える口座の一覧。env は REAL / PAPER / SIMULATED / UNKNOWN のどれかを事実で書く。"""
    return [{"account": "demo-0001", "label": "template account (ひな形の口座)", "env": "SIMULATED",
             "currencies": ["JPY"], "base_currency": "JPY"}]


def read_balance(secrets, account):
    """The balance per currency. cash is required. Leave out a field you cannot get, and give the reason in unavailable.
    通貨ごとの残高。cash は必須。取れない欄は省き、理由を unavailable に書く。"""
    return [{"currency": "JPY", "cash": "0", "unavailable": {"buying_power": "NOT_SUPPORTED"}}]


def read_positions(secrets, account):
    """Holdings. 保有。例 / example: {"instrument": {"market": "JP", "symbol": "7203"}, "quantity": "100", "avg_price": "2500.5", "currency": "JPY"}"""
    return []


# ---------------------------------------------------------------------------
# From here on, you can usually leave it as it is. / ここから下は、たいていそのままでよい。
# ---------------------------------------------------------------------------

def spec():
    """The declaration of abilities. Write only what it can do (QuantsDig does not call a feature that is not written).
    能力の宣言。できることだけを書く(書いていない機能を QRP は呼ばない)。"""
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
        # It does not distribute market data, so the declaration of terms stays "unknown". When you add market data, write the clauses you read in source (section 9).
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
            raise Refusal("INVALID_PARAMS", "hello.params.protocol must be {min, max} / hello.params.protocol は {min, max} です")
        ours = {"min": "%d.%d" % PROTOCOL_MIN, "max": "%d.%d" % PROTOCOL_MAX}
        # Use the newest MINOR that both sides speak, within the same MAJOR. / 同じ MAJOR の中で、両方が話せるいちばん新しい MINOR を使う。
        best = min(high, PROTOCOL_MAX)
        if best < max(low, PROTOCOL_MIN) or best[0] != PROTOCOL_MAX[0]:
            raise Refusal("PROTOCOL_MISMATCH", "the versions we speak do not overlap / 話せる版が重なりません", detail={"provider": ours})
        self.secrets = params.get("secrets") or {}
        self.greeted = True
        return {"protocol": "%d.%d" % best, "provider": {"name": NAME, "version": VERSION},
                "epoch": "e-" + INSTANCE,
                "instance": {"id": INSTANCE, "started_at": STARTED_AT.strftime("%Y-%m-%dT%H:%M:%SZ")},
                "now": now()}

    def account_of(self, params):
        """The account asked for. If omitted and there is exactly one account, that account. / account の指定。省略は、口座が1つならその口座。"""
        accounts = [row["account"] for row in read_accounts(self.secrets)]
        asked = (params or {}).get("account")
        if asked is None:
            if len(accounts) != 1:
                raise Refusal("ACCOUNT_AMBIGUOUS", "there is more than one account; give account / 口座が複数あります。account を指定してください")
            return accounts[0]
        if asked not in accounts:
            raise Refusal("INVALID_PARAMS", "no such account / その口座はありません")
        return asked

    def handle(self, method, params):
        if method == "hello":
            return self.hello(params or {})
        if not self.greeted:
            raise Refusal("INVALID_PARAMS", "send hello first / 最初に hello を送ってください")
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
            # It sends no notifications: every subscription asked for is refused (with a reason). / 通知は出さない: 頼まれた購読は全部断る(理由つき)。
            topics = (params or {}).get("topics") or []
            return {"granted": [], "denied": [{"topic": t.get("topic"), "reason": "NOT_SUPPORTED"} for t in topics]}
        if method in ("orders.place", "orders.cancel", "orders.amend"):
            # Read-only: it accepts no order at any stage. / 読み取りだけ。どの段階で頼まれても注文は受けない。
            raise Refusal("READ_ONLY_STAGE", "this provider is read-only / このプロバイダーは読み取りだけです")
        raise Refusal("METHOD_NOT_FOUND", "unknown method / 知らないメソッドです: %s" % method)


def utf8_stdio():
    """Make standard input and output UTF-8 (required). A message of the spec is one UTF-8 line (Provider Spec section 2.1), but Python opens
    a standard input or output that is not a terminal with the default encoding of the machine (cp932 on a Japanese Windows), and then
    QuantsDig cannot read a line that has non-ASCII text and the connection never starts. Keep the newline as "\n" too.
    標準入出力を UTF-8 にする(必須)。規格のメッセージは UTF-8 の1行(Provider Spec §2.1)だが、
    Python は端末でない標準入出力をその機械の既定の文字コードで開く(日本語の Windows では cp932)。
    そのままだと、日本語を含む行を QRP が読めず、接続が始まらない。改行も "\n" のままにする。"""
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stderr.reconfigure(encoding="utf-8", errors="backslashreplace")


def main():
    utf8_stdio()
    provider = Provider()
    log("%s %s started / を始めました" % (NAME, VERSION))
    for line in sys.stdin:  # When standard input closes, leave the loop and end. / 標準入力が閉じたらループを抜けて終わる。
        line = line.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
            request_id, method = request["id"], request["method"]
        except (ValueError, KeyError, TypeError):
            log("ignored a line that could not be read / 読めない行を無視しました")
            continue
        try:
            reply = {"id": request_id, "result": provider.handle(method, request.get("params"))}
        except Refusal as refusal:
            reply = {"id": request_id, "error": refusal.error}
        except Exception as error:  # An inner error is returned in the same shape too (only the type name, so that no secret gets into the text). / 中の誤りも、決まった形の失敗で返す(例外の文に秘密が混じらないよう型の名前だけ)。
            log("internal error / 内部の誤り: %s" % type(error).__name__)
            reply = {"id": request_id, "error": {"code": "INTERNAL", "message": "internal error / 内部の誤りです",
                                                  "retryable": False, "needs_human": False}}
        sys.stdout.write(json.dumps(reply, ensure_ascii=False) + "\n")
        sys.stdout.flush()  # Send each line at once; do not buffer. / 1行ずつすぐ送る。溜めない。
        if method == "shutdown":
            break


if __name__ == "__main__":
    main()
