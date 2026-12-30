#!/usr/bin/env python3
"""Provider Spec 0.1 の適合検査の実行器(docs/spec/provider.md §12)。

検査したいプロバイダを子プロセスとして起動し、標準入出力のJSONだけで試す。プロバイダの言語に依らない
(標準ライブラリだけ)。使い方:

    python3 examples/provider-mock/conformance.py -- python3 examples/provider-mock/mock_provider.py
    python3 examples/provider-mock/conformance.py --mock -- <mockと同じ x-mock.* を話す実装>

  * 既定は「どのプロバイダにも通る検査」だけ。口座に実際に書き込む検査は含まない
    (冪等・約定の検査は、書き込みが許される段階 stage=2 で、そのプロバイダが受ける注文を送る。
    実口座につなぐプロバイダには使わないこと。実口座に触れる工程は毎回ユーザーの明示承認が要る)。
  * `--readonly` は、読み取りだけのプロバイダ用。注文を送る検査(3 冪等、5 約定、6 時間切れ、8 通知)を流さない。
    **orders.place・orders.cancel は一度も送らない**(段階を確かめ損なったプロバイダが実口座へ注文を
    出してしまわないように)。段階の検査は、spec が注文の機能を宣言していないことの確認に替える。
    注文の機能を宣言しているプロバイダは、この検査で落ちる(実口座につながるものに書き込みの検査は流さない)。
  * `--mock` は、約定・シナリオを起こせる `x-mock.advance` / `x-mock.scenario` を話すプロバイダ用
    (決定的な約定、時間切れ、重複通知、epoch の変更の検査と、`x-mock.catch_at` で取得元の「今」を進める
    13(公表の遅れ・訂正の物語)を足す)。
  * 起動するコマンドの隣の `provider.json` が `kind: "secret"` の `params` を宣言していれば、検査は hello に**作り物の鍵**(本物ではない)を渡し、
    その値(か先頭・末尾の6文字)が標準エラーに出ていたら落とす。提供元が鍵を受けて外へつなぎに行く作りなら、`--no-secret-probe` で渡さない
    (`--` より前に書く)。宣言が隣に無ければ渡さない。
  * `--lang en` は、出力を英語にする(既定は日本語)。言葉・行の順・終了コードは同じ。
  * `--help`(`-h`)は、この使い方を出して 0 で終わる(`--` より前に書く)。
  * 起動するコマンドのどれかの隣に `provider.json` があれば、その `name`・`version` が、プロバイダが hello で名乗る物と同じかも見る
    (provider.py の `NAME`・`VERSION` と provider.json の食い違い)。隣に無ければ見ない。

出力の言葉(落ちたのではない 3 つ。どれも終了コードは変えない):
  * `SKIP`: その検査は流さなかった(`--readonly`、`--mock` が要る、など)。「対象なし」は、そのプロバイダに
    確かめる物がない(その機能を宣言していない)こと。
  * `PASS` に続く「一部は対象なし」: 検査は通った。ただし宣言していない機能の分は流していない。
  * `PART`: **宣言の形だけ確認した**。取得した行や cursor の検査は `--mock` の相手でしか流せず、流していない。
    最後の行にも「ただし実データの検査は未実行」と出る。この行を「全部合格」と読まないこと。

終了コード: 全部通れば 0、1つでも落ちれば 1。SKIP・PART は落ちではない(PART があっても 0)。
"""

import base64
import json
import os
import queue
import re
import subprocess
import sys
import threading
from datetime import datetime, timedelta, timezone
from decimal import Decimal

# `--lang en` の時は、日本語の文を英語にする関数(conformance_en.py)。日本語の時は None で、文はそのまま出る。
_TR = None


def tr(text):
    return text if _TR is None else _TR(text)


def catalog_of(name):
    """横の英語のカタログ(<name>.py)を、このファイルの置き場から読む(`python3 -I` でも読める)。"""
    import importlib.util
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), name + ".py")
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


TIMEOUT = 5.0
# hello で送る版の範囲 = 本体が話す範囲(crates/qrp-provider/src/session.rs の SUPPORTED)。本体につながる提供元が
# この検査で落ちないよう、2か所は同じにする。ずれたら試験(crates/qrp-cli/tests/kit_tools.rs)が落ちる。
PROTOCOL_MIN = "0.1"
PROTOCOL_MAX = "0.2"
DECIMAL = re.compile(r"^-?[0-9]+(\.[0-9]+)?$")
RFC3339_Z = re.compile(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?Z$")
ACCESS = {"GRANTED", "DENIED", "UNTESTED"}
INSTRUMENT_KEY = re.compile(r"^[A-Z0-9_]{1,16}$")
# 鍵が混ざりうる行の印(conformance.py と pit_check.py で同じ形)。**語があるだけでは落とさない**: 語(api key のように空白・_・-・. を
# はさむ形も、Authorization・Bearer・Cookie も)の後に、値らしい並びが続く時だけ。代入の形(`:` か `=`)は 8 文字以上の並び、
# 空白だけの形(`bearer xxxx`)は、数字・大文字・記号を含む並びか 20 文字以上の並び(英小文字だけの普通の単語 `expired` は通す)。
# URL の中の user:pw@ と user@ は今までどおり。「authorization failed (401)」「cookie expired」のような値の無い文は鍵らしい行にしない。
# 限り: 空白だけの形で、英小文字だけの鍵は見逃す。値そのものは、検査が渡した作り物の鍵(conformance.py)・渡した環境変数の値(pit_check.py)で別に見る。
class _SecretLine:
    _WORD = r"(?:pass(?:word|wd)|secret|(?:api|access|private|auth)[\s_.-]*key|token|authorization|bearer|cookie|credential)"
    _VALUE = r"""["']?(?:Bearer\s+|Basic\s+)?["']?(?P<v>[A-Za-z0-9+/=_~.\-]{8,})"""
    _URL = r"[a-z][a-z0-9+.-]*://[^/\s@]+@"
    _ASSIGN = _WORD + r"""["']?\s*[:=]\s*""" + _VALUE
    _LOOSE = _WORD + r"""["']?\s+""" + _VALUE
    pattern = "|".join([_ASSIGN, _LOOSE, _URL])  # 2つの道具が同じ式かを見るための文字列

    def __init__(self):
        self._assign = re.compile(self._ASSIGN, re.I)
        self._loose = re.compile(self._LOOSE, re.I)
        self._url = re.compile(self._URL, re.I)

    def search(self, line):
        if self._url.search(line) or self._assign.search(line):
            return True
        return any(re.search(r"[0-9A-Z+/=_~.\-]", m.group("v")) or len(m.group("v")) >= 20 for m in self._loose.finditer(line))


SECRET_WORDS = _SecretLine()

# 検査が hello で渡す作り物の鍵の値(本物ではない)。標準エラーにこの値(か先頭・末尾の6文字)が出たら、語に頼らず落とす。
FAKE_SECRET = "Zq7-Kd3mVx9Rb2Tw4Yp8"
PROBE_SECRET = True  # --no-secret-probe で False(作り物の鍵を渡さない)


def handed_pieces(value=FAKE_SECRET):
    return [value, value[:6], value[-6:]]


class Skip(Exception):
    pass


def version_of(text):
    """"0.2" → (0, 2)。"""
    major, minor = text.split(".")
    return (int(major), int(minor))


# 流した検査の中の「一部は流さなかった」(検査の関数が note で足し、main が検査ごとに空にして読む)。
# kind: "none" = 宣言していない機能の分(対象なし)、"declared" = 宣言の形だけ確認(実データの検査は未実行)。
NOTES = []


def note(kind, text):
    NOTES.append((kind, text))


class Provider:
    """子プロセスを起動し、応答(id つき)と通知(event つき)を分けて集める。"""

    def __init__(self, command):
        self.proc = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            # 規格のメッセージは UTF-8(§2.1)。機械の既定の文字コード(日本語の Windows では cp932)で読まない。
            text=True, encoding="utf-8", bufsize=1,
        )
        self.responses = queue.Queue()
        self.events = []
        self.stray = []  # メッセージでない標準出力の行
        self.stderr_lines = []
        self.next_id = 0
        threading.Thread(target=self._read_out, daemon=True).start()
        threading.Thread(target=self._read_err, daemon=True).start()

    def _read_out(self):
        for line in self.proc.stdout:
            line = line.strip()
            if not line:
                continue
            try:
                message = json.loads(line)
            except ValueError:
                self.stray.append(line)
                continue
            if not isinstance(message, dict):
                self.stray.append(line)
            elif "event" in message:
                self.events.append(message)
            elif "id" in message:
                self.responses.put(message)
            else:
                self.stray.append(line)

    def _read_err(self):
        for line in self.proc.stderr:
            self.stderr_lines.append(line)

    def send(self, method, params=None):
        self.next_id += 1
        message = {"id": self.next_id, "method": method, "params": params or {}}
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()
        return self.next_id

    def call(self, method, params=None, wait=True):
        request_id = self.send(method, params)
        if not wait:
            return request_id
        try:
            response = self.responses.get(timeout=TIMEOUT)
        except queue.Empty:
            raise AssertionError("%s に応答がありません(%s秒)" % (method, TIMEOUT))
        assert response.get("id") == request_id, "応答の id が合いません: %r" % response
        return response

    def result(self, method, params=None):
        response = self.call(method, params)
        assert "result" in response, "%s が失敗しました: %r" % (method, response.get("error"))
        return response["result"]

    def hello(self, stage, low=PROTOCOL_MIN, high=PROTOCOL_MAX, secrets=None):
        params = {"protocol": {"min": low, "max": high}, "client": {"name": "conformance", "version": "0"}, "stage": stage}
        if secrets:
            params["secrets"] = secrets
        return self.call("hello", params)

    def close(self):
        try:
            self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=TIMEOUT)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def wait_events(provider, count, topic=None):
    """通知が届くのを少し待つ(届いた分を返す)。"""
    import time
    end = time.time() + TIMEOUT
    while time.time() < end:
        got = [e for e in provider.events if topic in (None, e.get("event"))]
        if len(got) >= count:
            return got
        time.sleep(0.02)
    return [e for e in provider.events if topic in (None, e.get("event"))]


def order(client_id, symbol="1301", quantity="100", side="BUY"):
    return {"client_id": client_id, "instrument": {"market": "JP", "symbol": symbol}, "side": side,
            "quantity": quantity, "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"},
            "decision_day": "2026-01-05"}


# ---- 検査(各関数は例外を出せば落ち、Skip を出せば飛ばす) ----------------------------------

def declaration_beside(command):
    """起動コマンドのどれかの隣にある provider.json(宣言)。無ければ None(隣に置かない検査もある)。読めない・形が違う宣言も None。"""
    for token in command:
        if os.path.isfile(token):
            path = os.path.join(os.path.dirname(os.path.abspath(token)), "provider.json")
            if os.path.isfile(path):
                try:
                    with open(path, encoding="utf-8") as handle:
                        declared = json.load(handle)
                except (OSError, ValueError):
                    return None
                return declared if isinstance(declared, dict) else None
    return None


def check_hello(command, mock):
    p = Provider(command)
    try:
        r = p.hello(2)
        assert "result" in r, "hello が失敗(検査は本体と同じ %s〜%s を送った): %r" % (PROTOCOL_MIN, PROTOCOL_MAX, r.get("error"))
        # 共通の最大のMINOR = 検査が送った最大と、プロバイダが spec に書いた最大の小さい方(0.2 だけを話す相手なら 0.2)。
        theirs = p.result("spec")["protocol"]
        low, high = version_of(theirs["min"]), version_of(theirs["max"])
        common = min(version_of(PROTOCOL_MAX), high)
        assert max(version_of(PROTOCOL_MIN), low) <= common, \
            "hello が通ったのに、spec の版の範囲 %s〜%s が %s〜%s と重ならない" % (theirs["min"], theirs["max"], PROTOCOL_MIN, PROTOCOL_MAX)
        assert version_of(r["result"]["protocol"]) == common, \
            "共通の最大のMINORを返す(%s〜%s と %s〜%s なら %d.%d): %r" % (
                PROTOCOL_MIN, PROTOCOL_MAX, theirs["min"], theirs["max"], common[0], common[1], r["result"])
        assert r["result"]["provider"]["name"] and r["result"]["provider"]["version"]
        # 隣の provider.json(承認される宣言)の name・version と、プロバイダが名乗る物が同じ。違うと、置いた宣言と動く物が別の物になる
        # (version が違えば QuantsDig はつながない)。宣言が隣に無ければ見ない。
        declared = declaration_beside(command)
        if declared is not None:
            for key in ("name", "version"):
                assert declared.get(key) == r["result"]["provider"][key], \
                    "隣の provider.json の %s(%r)と、hello で名乗る %s(%r)が違う。provider.py の %s と provider.json を同じ文字列にする" % (
                        key, declared.get(key), key, r["result"]["provider"][key], key.upper())
        assert isinstance(r["result"]["epoch"], str)
        # instance と now は任意。返すなら形を守る(attach のプロバイダは返す)。
        instance = r["result"].get("instance")
        if instance is not None:
            assert instance["id"] and RFC3339_Z.match(instance["started_at"]), "instance は {id, started_at(UTC RFC 3339)}"
        if "now" in r["result"]:
            assert RFC3339_Z.match(r["result"]["now"]), "now はUTCのRFC 3339"
    finally:
        p.close()
    q = Provider(command)
    try:
        r = q.hello(2, "9.0", "9.9")
        e = r.get("error") or {}
        assert e.get("code") == "PROTOCOL_MISMATCH", "重ならない範囲は PROTOCOL_MISMATCH: %r" % r
        assert "provider" in (e.get("detail") or {}), "detail.provider に話せる範囲を返す"
    finally:
        q.close()


def check_spec(command, mock):
    p = Provider(command)
    try:
        p.hello(1)
        s = p.result("spec")
        assert s["provider"]["name"] and s["provider"]["version"]
        assert set(s["protocol"]) >= {"min", "max"}
        assert s["kind"] in ("manual", "virtual", "external")
        assert s["execution"] in ("HUMAN", "SIMULATED", "API")
        assert isinstance(s["features"], dict)
        place = s["features"].get("orders.place")
        if place:
            types = place["order_types"]
            assert isinstance(types, list) and types, "order_types は開いた一覧"
            for t in types:
                assert {"kind", "session", "valid"} <= set(t), "order_types は 種別×時間帯×有効期間"
            assert place.get("idempotency") in ("client_id", "sequence", "remark", "order_ref", "none")
            for cutoff in (place.get("cutoffs") or {}).values():
                assert cutoff["kind"] in ("BROKER_DEADLINE", "ADVISORY") and cutoff["time"] and cutoff["tz"]
        for market in (s.get("markets") or {}).values():
            for name, feature in market.items():
                assert feature.get("access") in ACCESS, "%s.access は GRANTED/DENIED/UNTESTED" % name
                if feature["access"] == "DENIED":
                    assert feature.get("reason"), "%s: DENIED には reason" % name
        # rules.ruleset は、手数料・拘束の規則セットのID(注文を出すプロバイダが名乗る。provider.md §0・§3)。
        # 本体は必須にしていない。注文の機能を宣言しない(日次だけ・配信だけの)プロバイダには求めない。
        if "orders.place" in s["features"]:
            assert (s.get("rules") or {}).get("ruleset"), "orders.place を宣言したら rules.ruleset を名乗る"
        elif "rules" in s:
            assert (s["rules"] or {}).get("ruleset"), "rules を書くなら ruleset を持つ"
        else:
            note("none", "rules.ruleset は注文の機能(orders.place)を宣言するプロバイダだけ")
        rules = s.get("account_rules")
        if rules is not None:
            assert set(rules) <= {"proceeds", "margin", "as_of"}, "account_rules の項目(§3.5)"
            assert rules.get("proceeds") in (None, "next_decision", "same_morning")
            margin = rules.get("margin") or {}
            assert set(margin) <= {"margin_rate", "margin_rate_leveraged", "min_margin_jpy",
                                   "maintenance_rate", "interest_rate", "term_months"}
            for key, value in margin.items():
                assert isinstance(value, (int, float)) and not isinstance(value, bool) and value >= 0, \
                    "account_rules.margin.%s は数(分からなければ省く)" % key
        terms = s.get("terms") or {}
        for key in ("compute_ok", "storable", "redistribute"):
            if key in terms:
                value = terms[key]
                value = value.get("value") if isinstance(value, dict) else value
                assert value in ("YES", "NO", "UNKNOWN", "CONDITIONAL"), "%s は三値+CONDITIONAL" % key
        e = p.call("no.such.method")
        err = e.get("error") or {}
        assert err.get("code") == "METHOD_NOT_FOUND"
        assert isinstance(err.get("retryable"), bool) and isinstance(err.get("needs_human"), bool), \
            "error には retryable と needs_human(真偽値)を必ず書く"
    finally:
        p.close()


def check_stage(command, mock, readonly=False):
    p = Provider(command)
    try:
        p.hello(1)
        if readonly:
            # 注文は一度も送らない: 段階を確かめ損なったプロバイダが実口座へ出してしまわないように。
            # 読み取りだけのプロバイダは、注文の機能を宣言していないことで確かめる。
            features = p.result("spec")["features"]
            for name in ("orders.place", "orders.cancel"):
                assert name not in features, "--readonly: %s を宣言しているプロバイダには使えない(注文を送る検査は流さない)" % name
            if "account.balance" in features:
                assert p.result("account.balance")["balances"], "段階1で残高が読める"
            else:
                note("none", "account.balance を宣言していない(残高が読めることの確認)")
            return
        for method, params in (("orders.place", order("stage-1")), ("orders.cancel", {"client_id": "stage-1"})):
            e = (p.call(method, params).get("error") or {})
            assert e.get("code") == "READ_ONLY_STAGE", "%s は段階1で READ_ONLY_STAGE: %r" % (method, e)
            assert e.get("retryable") is False and e.get("needs_human") is False
        if "account.balance" in p.result("spec")["features"]:
            b = p.result("account.balance")
            assert b["balances"], "段階1でも残高は読める"
        else:
            note("none", "account.balance を宣言していない(残高が読めることの確認)")
    finally:
        p.close()


def check_reads_and_shapes(command, mock):
    p = Provider(command)
    try:
        p.hello(1)
        spec = p.result("spec")
        # 口座の読み取りは、宣言した機能だけを確かめる(「無い機能は書かない」provider.md §3.1。本体も accounts.list は
        # 宣言があるときだけ呼ぶ)。日次だけ・配信だけのプロバイダは、口座が無いことで落とさない。
        if "account.balance" in spec["features"]:
            b = p.result("account.balance")
            assert RFC3339_Z.match(b["as_of"]), "as_of はUTCのRFC 3339: %r" % b["as_of"]
            assert b["method"] in ("auto", "declared")
            for row in b["balances"]:
                assert len(row["currency"]) == 3
                # cash は必須。買付余力・純資産は、基準通貨の行だけが持ってよい(取れない欄は省く)。
                assert isinstance(row["cash"], str) and DECIMAL.match(row["cash"]), "cash は10進の文字列: %r" % row["cash"]
                for key in ("buying_power", "net_liquidation"):
                    if key in row:
                        assert isinstance(row[key], str) and DECIMAL.match(row[key]), "%s は10進の文字列: %r" % (key, row[key])
                for key, code in (row.get("unavailable") or {}).items():
                    assert key not in row and isinstance(code, str) and code, "unavailable は省いた欄の理由コード"
        else:
            note("none", "account.balance を宣言していない(残高の値の形)")
        if "accounts.list" in spec["features"]:
            listed = p.result("accounts.list")
            assert RFC3339_Z.match(listed["as_of"])
            assert listed["accounts"], "accounts.list を宣言したら口座を1つ以上返す"
            for acct in listed["accounts"]:
                assert isinstance(acct["account"], str) and acct["account"]
                assert acct["env"] in ("REAL", "PAPER", "SIMULATED", "UNKNOWN"), "env は事実の4値"
                assert acct["currencies"] and all(len(c) == 3 for c in acct["currencies"])
                assert len(acct["base_currency"]) == 3 and acct["base_currency"] in acct["currencies"]
                for market, access in (acct.get("trade_access") or {}).items():
                    assert access in ("GRANTED", "DENIED", "UNKNOWN"), "trade_access は三値"
                assert all(v is not None for v in acct.values()), "取れない欄は省く(null で埋めない)"
            first = listed["accounts"][0]["account"]
            if "account.balance" in spec["features"]:
                again = p.result("account.balance", {"account": first})
                assert again["balances"], "account を渡した account.balance が読める"
        if "account.positions" in spec["features"]:
            pos = p.result("account.positions")
            assert RFC3339_Z.match(pos["as_of"])
            for row in pos["positions"]:
                assert isinstance(row["quantity"], str) and DECIMAL.match(row["quantity"])
                assert {"market", "symbol"} <= set(row["instrument"])
        else:
            note("none", "account.positions を宣言していない(建玉の値の形)")
        assert p.result("ping")["at"]
    finally:
        p.close()


def check_idempotency(command, mock):
    p = Provider(command)
    try:
        p.hello(2)
        spec = p.result("spec")
        mode = spec["features"]["orders.place"]["idempotency"]
        first = p.result("orders.place", order("idem-1"))
        again = p.result("orders.place", order("idem-1"))
        assert first["client_id"] == again["client_id"] == "idem-1"
        found = p.result("orders.list", {"client_id": "idem-1"})["orders"]
        assert len(found) == 1, "同じ client_id の注文は1つ(idempotency=%s): %d件" % (mode, len(found))
        bad = p.call("orders.place", order("idem-2", quantity="150")).get("error") or {}
        assert bad.get("code") == "ORDER_NOT_ALLOWED", "min_unit の倍数でない数量は ORDER_NOT_ALLOWED: %r" % bad
        assert bad.get("retryable") is False
        assert p.result("orders.list", {"client_id": "idem-2"})["orders"] == [], "拒否した注文は残らない"
    finally:
        p.close()


def check_fills(command, mock):
    if not mock:
        raise Skip("約定を起こす手段(--mock)がないため")
    p = Provider(command)
    try:
        p.hello(2)
        p.result("orders.place", order("fill-1", "1301", "100", "BUY"))
        p.result("orders.place", order("fill-2", "1302", "200", "BUY"))
        p.result("x-mock.advance")
        a = p.result("fills.list")
        b = p.result("fills.list")
        assert a["fills"] == b["fills"], "同じ問い合わせは同じ約定を返す"
        ids = [f["fill_id"] for f in a["fills"]]
        assert len(ids) == 2 and len(set(ids)) == 2, "fill_id は一意: %r" % ids
        for f in a["fills"]:
            assert DECIMAL.match(f["price"]) and DECIMAL.match(f["quantity"]) and RFC3339_Z.match(f["at"])
        cursor = a.get("next_cursor")
        assert cursor is None or isinstance(cursor, str), "cursor は不透明な文字列"
        after = p.result("fills.list", {"cursor": cursor})
        assert after["fills"] == [], "cursor の後には新しい約定がない"
        states = {o["client_id"]: o["state"] for o in p.result("orders.list")["orders"]}
        assert states == {"fill-1": "FILLED", "fill-2": "FILLED"}
    finally:
        p.close()


def check_lost_reply(command, mock):
    if not mock:
        raise Skip("応答を落とす手段(--mock)がないため")
    p = Provider(command)
    try:
        p.hello(2)
        p.result("x-mock.scenario", {"name": "drop_next_place_reply"})
        p.call("orders.place", order("lost-1"), wait=False)
        # 応答は来ない。QRPは UNKNOWN として扱い、再送せずに orders.list で確かめる。
        try:
            p.responses.get(timeout=0.5)
            raise AssertionError("応答が来てしまった(シナリオが効いていない)")
        except queue.Empty:
            pass
        p.next_id += 0
        found = p.result("orders.list", {"client_id": "lost-1"})["orders"]
        assert len(found) == 1 and found[0]["state"] in ("PENDING", "UNKNOWN"), found
        assert len(p.result("orders.list")["orders"]) == 1, "再送していないので注文は1つ"
    finally:
        p.close()


def check_events(command, mock):
    if not mock:
        raise Skip("通知を起こす手段(--mock)がないため")
    p = Provider(command)
    try:
        p.hello(2)
        sub = p.result("subscribe", {"topics": [{"topic": "orders"}, {"topic": "fills"}, {"topic": "bogus"}]})
        assert set(sub["granted"]) == {"orders", "fills"}
        assert [d["topic"] for d in sub["denied"]] == ["bogus"] and sub["denied"][0]["reason"]
        p.result("x-mock.scenario", {"name": "duplicate_fill_event"})
        p.result("orders.place", order("ev-1"))
        p.result("x-mock.advance")
        got = wait_events(p, 4)
        assert got, "通知が届かない"
        epochs = {e["epoch"] for e in got}
        assert len(epochs) == 1, "同じ接続の epoch は同じ"
        seqs = [e["seq"] for e in got]
        assert seqs == sorted(seqs) and len(set(seqs)) == len(seqs), "seq は epoch 内で単調: %r" % seqs
        for e in got:
            assert RFC3339_Z.match(e["at"]) and e["event"] in ("orders", "fills")
        fills = [e["data"]["fill_id"] for e in got if e["event"] == "fills"]
        assert len(fills) == 2 and len(set(fills)) == 1, "重複した約定の通知は fill_id で除ける: %r" % fills
        before = next(iter(epochs))
        p.result("x-mock.scenario", {"name": "new_epoch"})
        sessions = wait_events(p, 1, "session")
        assert sessions and sessions[-1]["epoch"] != before, "再接続で epoch が変わる"
        assert sessions[-1]["data"]["layer"] in (1, 2, 3)
    finally:
        p.close()


def secrets_to_hand(command):
    """隣の provider.json が `kind: "secret"` と宣言した名前に、作り物の鍵を渡す。宣言が無ければ渡さない(提供元の鍵なしの動きを変えない)。"""
    declared = declaration_beside(command) if PROBE_SECRET else None
    params = declared.get("params") if isinstance(declared, dict) else None
    names = [x["name"] for x in params if isinstance(x, dict) and x.get("kind") == "secret" and isinstance(x.get("name"), str)] if isinstance(params, list) else []
    return {name: FAKE_SECRET for name in names}


def check_process(command, mock):
    handed = secrets_to_hand(command)
    p = Provider(command)
    try:
        p.hello(1, secrets=handed)
        p.result("spec")
        p.result("ping")
    finally:
        p.close()
    assert p.proc.returncode is not None, "標準入力のEOFで終わる"
    assert not p.stray, "標準出力にメッセージ以外がある: %r" % p.stray[:3]
    if handed:
        pieces = handed_pieces()
        echoed = [l for l in p.stderr_lines if any(x in l for x in pieces)]
        # 渡したのは作り物の値だが、行の中身は出さない(同じ書き方で本物の鍵も出ているかもしれない)。
        assert not echoed, "標準エラーに、検査が渡した作り物の鍵の値(の一部)が出ている(%d 行。行の中身は出さない。鍵を標準エラーに書かない)" % len(echoed)
    leaked = [l for l in p.stderr_lines if SECRET_WORDS.search(l)]
    # 行の中身は出さない(この出力を AI や Issue に貼っても、秘密が増えないように)。
    assert not leaked, "標準エラーに秘密らしい行がある(%d 行。行の中身は出さない。提供元の標準エラーを自分で見て直す)" % len(leaked)


def check_history(command, mock):
    """0.2: datasets の宣言の形と、宣言した1つを1回だけ取って行の形を確かめる。"""
    p = Provider(command)
    try:
        r = p.hello(1)
        if "result" not in r or version_of(r["result"]["protocol"]) < (0, 2):
            raise Skip("対象なし: 0.2 を話さない(話し合いで決まった版が 0.2 に届かない)")
        s = p.result("spec")
        found = []
        for market, features in (s.get("markets") or {}).items():
            history = features.get("market.history") or {}
            for d in history.get("datasets") or []:
                assert d["id"] and d["shape"], "datasets の各要素は id と shape を持つ"
                assert isinstance(d.get("granularity"), dict) and d["granularity"], "granularity は足ごとの事実"
                for grain in d["granularity"].values():
                    if grain.get("from") is not None:
                        assert RFC3339_Z.match(grain["from"]) or re.match(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$", grain["from"])
                    if grain.get("max_span_s") is not None:
                        assert isinstance(grain["max_span_s"], int) and grain["max_span_s"] > 0
                if d["shape"] == "bar":
                    assert d.get("sides") and set(d["sides"]) <= {"TRADE", "BID", "ASK"}, "bar は sides を宣言する"
                access = d.get("access", history.get("access"))
                assert access in ACCESS
                if d["shape"] == "bar" and access == "GRANTED" and d.get("symbols"):
                    found.append(d)
        if not found:
            raise Skip("対象なし: 取れる bar の dataset を宣言していない")
        d = found[0]
        name, grain = sorted(d["granularity"].items())[0]
        if not mock:
            note("declared", "宣言の形は確認した。行の検査(market.history の取得)は未実行: 実際の取得元へ要求を出すので --mock の相手でだけ流す")
            return
        start = grain["from"]
        end = "2025-12-01T12:00:00Z"
        page = p.result("market.history", {"dataset": d["id"], "symbol": d["symbols"][0],
                                           "granularity": name, "from": start, "to": end})
        rows = page["rows"]
        assert rows, "宣言した期間の行を返す"
        last = None
        for row in rows:
            assert RFC3339_Z.match(row["t"]) and start <= row["t"] < end, "t は足の始まり(UTC)で、頼んだ期間の中"
            assert last is None or last < row["t"], "行は t の昇順で重複なし"
            last = row["t"]
            for side in d["sides"]:
                prices = row[side.lower()]
                assert len(prices) == 4 and all(DECIMAL.match(x) for x in prices), "各側は [始値, 高値, 安値, 終値] の10進文字列"
        assert RFC3339_Z.match(page["next_from"]) and start < page["next_from"] <= end, \
            "max_span_s を超える期間は next_from で続きを知らせる"
        if "final_through" in page:
            assert RFC3339_Z.match(page["final_through"])
        e = p.call("market.history", {"dataset": d["id"], "symbol": d["symbols"][0],
                                      "granularity": name, "from": end, "to": start})
        assert (e.get("error") or {}).get("code") == "INVALID_PARAMS", "from >= to は INVALID_PARAMS"
    finally:
        p.close()


def check_instruments(command, mock):
    """銘柄の宣言 instruments(任意・案): 宣言した銘柄ごとの桁・刻み・pip の整合と、宣言以外を断ること。

    宣言した提供元だけに課す(宣言しない提供元は対象なし。symbols だけの宣言は今までどおり)。"""
    p = Provider(command)
    try:
        r = p.hello(1)
        if "result" not in r or version_of(r["result"]["protocol"]) < (0, 2):
            raise Skip("対象なし: 0.2 を話さない(話し合いで決まった版が 0.2 に届かない)")
        s = p.result("spec")
        found = []
        for market, features in (s.get("markets") or {}).items():
            history = features.get("market.history") or {}
            for d in history.get("datasets") or []:
                if "instruments" in d:
                    found.append(d)
        if not found:
            raise Skip("対象なし: 銘柄の宣言(instruments)をしていない")
        synthetic = False
        for d in found:
            listed = d["instruments"]
            assert isinstance(listed, list) and listed, "instruments は銘柄の配列"
            assert len(listed) <= 256, "1つの提供元の銘柄は256まで"
            assert all(isinstance(i["key"], str) and INSTRUMENT_KEY.match(i["key"]) for i in listed), \
                "key は A-Z 0-9 _ の1〜16文字(大文字小文字を区別)"
            keys = [i["key"] for i in listed]
            assert len(set(keys)) == len(keys), "instruments の key は重複しない"
            assert d.get("symbols") is not None and set(keys) == set(d["symbols"]), \
                "instruments の key の集合は symbols と同じ(宣言の並びには意味を持たせない)"
            shown = [i["display"] for i in listed]
            assert all(isinstance(x, str) and x for x in shown) and len(set(shown)) == len(shown), \
                "display は空でない文字列で、重複しない"
            for i in listed:
                for name in ("base", "quote"):
                    assert isinstance(i[name], str) and i[name], "base と quote は空でない文字列"
                digits = i["price_digits"]
                assert isinstance(digits, int) and not isinstance(digits, bool) and 0 <= digits <= 10, \
                    "price_digits は 0〜10 の整数"
                for name in ("tick", "pip"):
                    assert isinstance(i[name], str) and DECIMAL.match(i[name]) and Decimal(i[name]) > 0, \
                        "tick と pip は正の10進文字列"
                unit = Decimal(1).scaleb(-digits)
                assert Decimal(i["tick"]) % unit == 0, "tick は price_digits の桁の倍数(桁の取り違えを断つ)"
                assert Decimal(i["pip"]) % Decimal(i["tick"]) == 0, "pip は tick の整数倍"
                assert i.get("synthetic", False) in (True, False), "synthetic は真偽"
                assert i.get("synthetic", False) == bool(s.get("x-synthetic", False)), \
                    "銘柄の synthetic は提供元の synthetic と一致(合成と実を混ぜない)"
                synthetic = synthetic or i.get("synthetic", False) is True
        # 登録後に変えられない欄は、同じキーで変えない(もう一度 spec を読んでも、起動し直しても同じ)。
        fixed = ("display", "base", "quote", "price_digits", "tick", "pip", "synthetic")

        def held(spec):
            found_in = {}
            for features in (spec.get("markets") or {}).values():
                for dataset in (features.get("market.history") or {}).get("datasets") or []:
                    for i in dataset.get("instruments") or []:
                        found_in[(dataset["id"], i["key"])] = {name: i.get(name) for name in fixed}
            return found_in

        before = held(s)
        assert held(p.result("spec")) == before, "同じキーの桁・刻み・pip・synthetic などは、もう一度 spec を読んでも変わらない"
        again = Provider(command)
        try:
            again.hello(1)
            assert held(again.result("spec")) == before, "同じキーの桁・刻み・pip・synthetic などは、起動し直しても変わらない(変えるなら新しいキー)"
        finally:
            again.close()
        if synthetic:
            assert s.get("execution") == "SIMULATED", \
                "synthetic な銘柄を宣言する提供元は execution が SIMULATED(実の注文の口に合成の銘柄を載せない)"
            accounts = p.call("accounts.list")
            if "result" in accounts:
                for account in accounts["result"].get("accounts", accounts["result"].get("items", [])):
                    assert account.get("env") != "LIVE", "synthetic な銘柄を宣言する提供元の口座は実口座(LIVE)でない"
        if not mock:
            note("declared", "宣言の形は確認した。行の桁・刻みの検査(market.history の取得)は未実行: 実際の取得元へ要求を出すので --mock の相手でだけ流す")
            return
        d = found[0]
        first = d["instruments"][0]
        name, grain = sorted(d["granularity"].items())[0]
        start = grain["from"]
        if re.match(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$", start):
            start += "T00:00:00Z"
        begin = datetime.strptime(start[:19], "%Y-%m-%dT%H:%M:%S")
        end = (begin + timedelta(hours=1)).strftime("%Y-%m-%dT%H:%M:%SZ")
        page = p.result("market.history", {"dataset": d["id"], "symbol": first["key"],
                                           "granularity": name, "from": start[:19] + "Z", "to": end})
        tick = Decimal(first["tick"])
        for row in page["rows"]:
            for side in d["sides"]:
                for price in row[side.lower()]:
                    value = Decimal(price)
                    assert -value.as_tuple().exponent <= first["price_digits"], "値の小数の桁は price_digits 以内"
                    assert value % tick == 0, "値は tick の倍数"
        if not page["rows"]:
            note("none", "取れた行がなく、桁・刻みは未確認")
        e = p.call("market.history", {"dataset": d["id"], "symbol": "ZZZ_NOT_DECLARED",
                                      "granularity": name, "from": start[:19] + "Z", "to": end})
        assert (e.get("error") or {}).get("code") == "INVALID_PARAMS", "宣言していない銘柄は INVALID_PARAMS"
    finally:
        p.close()


# ---------------------------------------------------------------------------
# QuantsDig 本体(Service)の判定の写し: 本体が使わない・断る物だけを「落ちる」と言うための関数。
# 本体の判定(crates/qrp-cli/src/provider_data.rs の declaration、crates/qrp-provider/src/data.rs の
# datasets・page)と同じ答えを返す。同じ表(crates/qrp-cli/tests/golden/provider_data_verdicts.json)を
# 本体の試験(Rust)とこの写しの試験(service_verdicts_test.py)の両方が読むので、本体が変わればどちらかが落ちる。
# このブロックは conformance.py と pit_check.py で同じ文面(service_verdicts_test.py が確かめる)。
# 仕様の側の検査(宣言の形・値の形)は別にある。ここは、仕様が許していても本体が断る物(例: 頼んだ期間の外の行、桁あふれの decimal)も含め、本体の答えだけを写す。
# ---------------------------------------------------------------------------

SERVICE_ENTITY_KINDS = ("instrument", "fx_pair", "currency", "market", "custom")
SERVICE_FIELD_TYPES = ("decimal", "integer", "string", "boolean")
SERVICE_RESERVED_COLUMNS = ("entity", "usable_from", "period", "period_end", "published_at", "fetched_at", "batch")
SERVICE_BUILTIN_SOURCES = ("jquants", "jpx", "boj", "ecb", "cftc", "bis")


def _service_named(text, extra):
    return isinstance(text, str) and re.fullmatch("[a-z0-9" + extra + "]+", text) is not None


def _service_get(value, *keys):
    """JSON の値の中を辿る。途中が無い・オブジェクトでなければ None(本体の value["a"]["b"] と同じ)。"""
    for key in keys:
        value = value.get(key) if isinstance(value, dict) else None
    return value


def service_declaration(provider, spec_data, entry):
    """本体が spec.data の dataset の1項目をどうするか。返り値は (判定, 理由の文, 穴に入れる値の並び)。
    判定は "used"(取り込む)・"ignored"(dataset とみなさない: id か shape が文字列でない)・本体の
    「使わない」のコード(SHAPE_NOT_USED・ENTITY_NOT_USED・PERIOD_NOT_USED・FIELD_TYPE_NOT_USED・
    AVAILABILITY_NOT_USED・NAME_NOT_USED・ACCESS_NOT_GRANTED)。判定の順も本体と同じ。"""
    if not isinstance(entry, dict) or not isinstance(entry.get("id"), str) or not isinstance(entry.get("shape"), str):
        return "ignored", "", ()
    spec_data = spec_data if isinstance(spec_data, dict) else {}
    if entry["shape"] != "series":
        return "SHAPE_NOT_USED", "QuantsDig は series 以外の形をまだ取り込まない", ()
    if _service_get(entry, "entity", "kind") not in SERVICE_ENTITY_KINDS:
        return "ENTITY_NOT_USED", "entity.kind は instrument・fx_pair・currency・market・custom のどれか(それ以外の種類は、仕様 3.4 のとおり QuantsDig が使わない)", ()
    if _service_get(entry, "period", "kind") not in ("date", "time"):
        return "PERIOD_NOT_USED", "period.kind は date か time", ()
    fields = [f for f in (entry.get("fields") if isinstance(entry.get("fields"), list) else [])
              if isinstance(f, dict) and isinstance(f.get("name"), str) and isinstance(f.get("type"), str)]
    if not fields:
        return "FIELD_TYPE_NOT_USED", "fields が空(name と type が文字列でない項目は、QuantsDig は数えない)", ()
    for f in fields:
        if f["type"] not in SERVICE_FIELD_TYPES:
            return "FIELD_TYPE_NOT_USED", "%s の type は decimal・integer・string・boolean のどれか(float・number・x- の型は QuantsDig が取り込まない)", (f["name"],)
    availability = _service_get(entry, "publication", "availability")
    if (availability if isinstance(availability, str) else "next_day") not in ("next_day", "instant"):
        return "AVAILABILITY_NOT_USED", "publication.availability は next_day か instant", ()
    version = entry.get("schema_version")
    version = version if isinstance(version, int) and not isinstance(version, bool) and 0 <= version < 2 ** 32 else 1
    names = [f["name"] for f in fields]
    if not _service_named(provider, "_-"):
        return "NAME_NOT_USED", "プロバイダー名 %r は英小文字・数字・「-」「_」だけ", (provider,)
    if not _service_named(entry["id"], "._") or entry["id"].startswith(".") or entry["id"].endswith("."):
        return "NAME_NOT_USED", "dataset の id %r は英小文字・数字・「.」「_」だけで、「.」で始まらず終わらない", (entry["id"],)
    if version < 1:
        return "NAME_NOT_USED", "schema_version は 1 以上", ()
    for name in names:
        if not _service_named(name, "_"):
            return "NAME_NOT_USED", "fields の name %r は英小文字・数字・「_」だけ", (name,)
        if name in SERVICE_RESERVED_COLUMNS:
            return "NAME_NOT_USED", "fields の name %r は QuantsDig が付ける列の名前(entity・usable_from・period・period_end・published_at・fetched_at・batch)と同じ", (name,)
    for name in names:
        if names.count(name) > 1:
            return "NAME_NOT_USED", "fields の name %r が重なっている", (name,)
    if provider in SERVICE_BUILTIN_SOURCES:
        return "NAME_NOT_USED", "プロバイダー名 %r は、QuantsDig が自分で読む取得元(jquants・jpx・boj・ecb・cftc・bis)の名前と同じ", (provider,)
    access = entry["access"] if "access" in entry else spec_data.get("access")
    if access != "GRANTED":
        return "ACCESS_NOT_GRANTED", "access が GRANTED ではない", ()
    return "used", "", ()


def _service_civil_days(year, month, day):
    y = year - 1 if month <= 2 else year
    era = y // 400
    yoe = y - era * 400
    doy = (153 * ((month + 9) % 12) + 2) // 5 + day - 1
    return era * 146097 + yoe * 365 + yoe // 4 - yoe // 100 + doy - 719468


def _service_seconds(text):
    """UTC の RFC 3339(YYYY-MM-DDTHH:MM:SS[.小数]Z)を UNIX 秒に。読めなければ None(本体の parse_rfc3339_utc と同じ)。"""
    if not isinstance(text, str):
        return None
    try:
        b = text.encode("utf-8")
    except UnicodeEncodeError:
        return None
    if len(b) < 20 or b[4:5] != b"-" or b[7:8] != b"-" or b[10:11] != b"T" or b[13:14] != b":" or b[16:17] != b":" or b[-1:] != b"Z":
        return None
    parts = []
    for low, high in ((0, 4), (5, 7), (8, 10), (11, 13), (14, 16), (17, 19)):
        chunk = b[low:high]
        if not chunk.isdigit() or len(chunk) != high - low:
            return None
        parts.append(int(chunk))
    year, month, day, hour, minute, second = parts
    fraction = b[19:-1]
    if fraction and not (fraction[:1] == b"." and len(fraction) > 1 and fraction[1:].isdigit()):
        return None
    if not (1 <= month <= 12 and 1 <= day <= 31 and hour <= 23 and minute <= 59 and second <= 60):
        return None
    return _service_civil_days(year, month, day) * 86400 + hour * 3600 + minute * 60 + second


def _service_day(text):
    if not isinstance(text, str) or len(text.encode("utf-8", "replace")) != 10:
        return None
    seconds = _service_seconds(text + "T00:00:00Z")
    return None if seconds is None else seconds // 86400


def _service_micros(text):
    seconds = _service_seconds(text)
    if seconds is None:
        return None
    fraction = text[19:-1][1:]
    return seconds * 1000000 + int((fraction + "000000")[:6])


def _service_decimal(text):
    digits = text[1:] if text.startswith("-") else text
    whole, _, part = digits.partition(".") if "." in digits else (digits, "", "0")
    plain = lambda s: s != "" and re.fullmatch("[0-9]+", s) is not None
    if not (plain(whole) and plain(part)):
        return False
    return float(text) not in (float("inf"), float("-inf"))


def _service_integer(text):
    digits = text[1:] if text.startswith("-") else text
    if re.fullmatch("[0-9]+", digits) is None:
        return False
    digits = digits.lstrip("0") or "0"  # 先頭の 0 はいくつあってもよい(長さの上限に数えない)
    return len(digits) <= 19 and int(digits) <= (2 ** 63 if text.startswith("-") else 2 ** 63 - 1)


def service_page_problem(answer, dated, fields, asked=(None, None)):
    """data.read の答え1回分を、本体が受け入れるか。受け入れる時は None、断る時は (理由の文, 穴に入れる値の並び)。
    断ると、その答えを含む取り込みの1まとまり(最大20回の data.read)の行は1行も取り込まれない(502 PROVIDER_BAD_ANSWER)。fields は宣言した (name, type) の並び、
    asked は頼んだ期間 (period_from, period_to) の文字列(無ければ None)。"""
    rows = answer.get("rows") if isinstance(answer, dict) else None
    if not isinstance(rows, list):
        return "答えに rows の配列がない", ()
    kind = _service_day if dated else _service_micros
    low, high = (kind(text) if text is not None else None for text in asked)
    declared = dict(fields)
    for row in rows:
        row = row if isinstance(row, dict) else {}
        entity = row.get("entity")
        if not isinstance(entity, str) or not entity or len(entity.encode("utf-8", "replace")) > 200:
            return "行の entity は、空でない文字列で200バイト以下", ()
        for key in ("period", "period_end"):
            value = row.get(key)
            if value is not None and kind(value) is None:
                return ("%s が日付(YYYY-MM-DD)ではない" if dated else "%s が UTC の RFC 3339 の時刻(YYYY-MM-DDTHH:MM:SSZ)ではない"), (key,)
        if row.get("period") is None:
            return "行に period がない", ()
        period, end = kind(row["period"]), kind(row.get("period_end")) if row.get("period_end") is not None else None
        if (low is not None and period < low) or (high is not None and period >= high):
            return "頼んだ期間(period_from 以上・period_to 未満)の外の period の行がある", ()
        if end is not None and end < period:
            return "period_end が period より前", ()
        if row.get("published_at") is not None and _service_micros(row["published_at"]) is None:
            return "published_at が UTC の RFC 3339 の時刻ではない", ()
        stated = row.get("fields")
        if not isinstance(stated, dict):
            return "行に fields(オブジェクト)がない", ()
        for name in stated:
            if name not in declared:
                return "宣言していない欄 %s を行が書いている", (name,)
        for name, kind_name in fields:
            value = stated.get(name)
            if value is None:
                continue
            if kind_name == "decimal" and not (isinstance(value, str) and _service_decimal(value)):
                return "%s が10進の文字列ではない", (name,)
            if kind_name == "integer" and not (isinstance(value, str) and _service_integer(value)):
                return "%s が整数の文字列ではない", (name,)
            if kind_name == "string" and not isinstance(value, str):
                return "%s が文字列ではない", (name,)
            if kind_name == "boolean" and not isinstance(value, bool):
                return "%s が真偽値ではない", (name,)
    cursor = answer.get("next_cursor")
    if cursor is not None and not (isinstance(cursor, str) and cursor and len(cursor.encode("utf-8", "replace")) <= 4096):
        return "next_cursor が文字列ではない(空・4096バイト超も不可)", ()
    complete = answer.get("complete")
    if complete is not None and not isinstance(complete, bool):
        return "complete が真偽値ではない", ()
    if complete is False and cursor is None:
        return "complete が偽なのに next_cursor がない", ()
    return None


def service_storable(entry, spec_data, spec):
    """本体が terms.storable をどう読むか: "YES"・"CONDITIONAL"・"NO:<値>"(取り込みを断る。宣言が無ければ NO:UNDECLARED)。
    dataset・spec.data・spec の terms の順で、storable を持つ最初の物を読む。"""
    for terms in (_service_get(entry, "terms"), _service_get(spec_data, "terms"), _service_get(spec, "terms")):
        if isinstance(terms, dict) and "storable" in terms:
            value = terms["storable"]
            name = value if isinstance(value, str) else _service_get(value, "value")
            name = name if isinstance(name, str) else "UNKNOWN"
            return name if name in ("YES", "CONDITIONAL") else "NO:" + name
    return "NO:UNDECLARED"


def check_data(command, mock):
    """0.4: data.datasets の宣言の形と、宣言した1つを取って行の形と cursor を確かめる。"""
    day = re.compile(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$")
    name = re.compile(r"^[a-z0-9_]+$")
    integer = re.compile(r"^-?[0-9]+$")
    signed = re.compile(r"^-?[0-9]+(\.[0-9]+)?$")
    p = Provider(command)
    try:
        # 版の範囲は本体と同じ(spec.data は版の番号によらず読む。provider.md §3.4)。
        r = p.hello(1)
        if "result" not in r:
            raise Skip("hello が通らない")
        s = p.result("spec")
        data = s.get("data") or {}
        found = []
        service_name = (s.get("provider") or {}).get("name")
        for d in data.get("datasets") or []:
            assert d["id"] and d["shape"], "data.datasets の各要素は id と shape を持つ"
            assert re.match(r"^[a-z0-9._]+$", d["id"]), "id は英小文字・数字・「.」「_」"
            assert isinstance(d.get("schema_version", 1), int) and d.get("schema_version", 1) >= 1
            if d["shape"] != "series":
                assert d["shape"].startswith("x-"), "0.4 が決める形は series だけ。ほかは x- で始める"
                continue
            assert isinstance((d.get("entity") or {}).get("kind"), str), "series は entity.kind を宣言する"
            assert (d.get("period") or {}).get("kind") in ("date", "time"), "period.kind は date か time"
            fields = d.get("fields") or []
            assert fields, "series は fields を宣言する"
            names = [f["name"] for f in fields]
            assert all(name.match(n) for n in names) and len(set(names)) == len(names), \
                "fields の name は英小文字・数字・「_」で重ならない"
            assert all(isinstance(f.get("type"), str) for f in fields), "fields は type を持つ"
            publication = d.get("publication") or {}
            assert publication.get("availability", "next_day") in ("next_day", "instant"), "publication.availability は next_day か instant"
            access = d.get("access", data.get("access"))
            assert access in ACCESS, "access は GRANTED・DENIED・UNTESTED のどれか(dataset に無ければ spec.data の access)"
            # ここまでは仕様の検査。ここからは QuantsDig 本体が実際に使う・断る物(仕様より狭い所がある)。
            if isinstance(service_name, str):  # 名前が文字列でない spec は、2 の検査が落とす
                verdict, reason, shown = service_declaration(service_name, data, d)
                assert verdict in ("used", "ACCESS_NOT_GRANTED"), \
                    tr("QuantsDig はこの dataset を使わない(%s): %s") % (verdict, tr(reason) % shown)
            if access == "GRANTED":
                found.append(d)
        if not found:
            raise Skip("対象なし: 取れる series の dataset を宣言していない")
        if not mock:
            note("declared", "宣言の形は確認した。行と cursor の検査(data.read の取得)は未実行: 実際の取得元へ要求を出すので --mock の相手でだけ流す")
            return
        d = found[0]
        types = {f["name"]: f["type"] for f in d["fields"]}
        dated = d["period"]["kind"] == "date"
        stamp = day if dated else RFC3339_Z

        def rows_of(page, period=(None, None)):
            for row in page["rows"]:
                assert isinstance(row["entity"], str) and row["entity"], "行は entity を持つ"
                assert stamp.match(row["period"]), "period は宣言した種類(日付か UTC の時刻)"
                if row.get("period_end") is not None:
                    assert stamp.match(row["period_end"]) and row["period_end"] >= row["period"]
                if row.get("published_at") is not None:
                    assert RFC3339_Z.match(row["published_at"]), "published_at は UTC の RFC 3339"
                assert isinstance(row["fields"], dict), "行は fields を持つ"
                for key, value in row["fields"].items():
                    assert key in types, "行の値は宣言した fields だけ"
                    kind = types[key]
                    if value is None:
                        continue
                    if kind == "decimal":
                        assert isinstance(value, str) and signed.match(value), "decimal は10進の文字列"
                    elif kind == "integer":
                        assert isinstance(value, str) and integer.match(value), "integer は10進の文字列"
                    elif kind == "string":
                        assert isinstance(value, str)
                    elif kind == "boolean":
                        assert isinstance(value, bool)
            problem = service_page_problem(page, dated, [(f["name"], f["type"]) for f in d["fields"]], period)
            assert problem is None, \
                tr("QuantsDig はこの答えを断る(その答えを含む取り込みの1まとまり(最大20回の data.read)の行は、1行も取り込まれない。502 PROVIDER_BAD_ANSWER): %s") % (tr(problem[0]) % problem[1])
            return page["rows"]

        # cursor なしで最初から。complete が偽なら next_cursor で続きを頼める。
        page = p.result("data.read", {"dataset": d["id"]})
        rows = rows_of(page)
        assert rows, "宣言した dataset の行を返す"
        assert isinstance(page.get("complete", "next_cursor" not in page), bool)
        seen, calls = len(rows), 1
        while page.get("complete") is False:
            assert isinstance(page.get("next_cursor"), str) and page["next_cursor"], \
                "complete が偽の答えは next_cursor を持つ"
            page = p.result("data.read", {"dataset": d["id"], "cursor": page["next_cursor"]})
            seen += len(rows_of(page))
            calls += 1
            assert calls < 1000, "cursor が進まない"
        if page.get("next_cursor"):
            # 全部返した後の cursor: 新しい行は無い(同じ行をもう一度返さない)。
            again = p.result("data.read", {"dataset": d["id"], "cursor": page["next_cursor"]})
            assert rows_of(again) == [] and again.get("complete", True) is True, \
                "最後の next_cursor の後に、新しく公表された行が無ければ行は空"
        # 期間で頼む: period_from <= period < period_to で、period の昇順。
        first = rows[0]["period"]
        later = sorted({row["period"] for row in rows})
        if len(later) > 1:
            asked = p.result("data.read", {"dataset": d["id"], "period_from": first, "period_to": later[1]})
            got = rows_of(asked, (first, later[1]))
            assert got and all(first <= row["period"] < later[1] for row in got), "行は頼んだ期間の中"
            assert [row["period"] for row in got] == sorted(row["period"] for row in got)
        e = p.call("data.read", {"dataset": "x-not-declared"})
        assert (e.get("error") or {}).get("code") == "NOT_SUPPORTED", "宣言していない dataset は NOT_SUPPORTED"
    finally:
        p.close()


# 13 の期待値: 模擬の漁獲(mock.catch.d1)を、日ごとの取り込み(毎日 17:30 日本時間)で受け取った時に、
# 各時刻に見えるべき値(観測日 → 漁獲量)。手で書いた表(docs/spec/data.md 4.23 の決まりから出した)で、
# 試験(Rust の series_pit_table)と同じ物語・同じ値。この表を、試験に合わせて直さない。
CATCH_VIEWS = [
    ("03-02 17:29", {"02-27": "80"}),  # 公表(17:00)より受け取り(17:30)が遅い行は、受け取る前は見えない
    ("03-04 18:00", {"02-27": "80", "03-02": "100", "03-03": "120"}),  # 公表が遅れた行は、公表の後に見える
    ("03-05 18:00", {"02-27": "80", "03-02": "108", "03-03": "120", "03-05": "65"}),  # 訂正と、同じ時刻の2行(後の行)
    ("03-06 18:00", {"02-27": "80", "03-02": "108", "03-03": "120", "03-04": "95", "03-05": "65"}),  # 受け取りが遅れた行
    ("03-10 18:00", {"02-27": "80", "03-02": "108", "03-03": "120", "03-04": "95", "03-05": "110"}),  # 後からの訂正
]


def check_catch_story(command, mock):
    """13 公表の遅れ・訂正・言い直し(--mock だけ)。模擬の漁獲(mock.catch.d1)を、取得元の「今」(x-mock.catch_at)を
    進めながら日ごとに取り込み、読める時刻の決まり(data.md 4.23)を小さな参照実装で当てた見え方が、手で書いた
    表(CATCH_VIEWS)と合う。取得元の側の約束(公表の時刻は返した時より先でない、公表の時刻が分からない行には付けない、
    cursor で公表の順、QRP が付ける物を取得元が付けない)も、mock の答えで確かめる。
    第三者のプロバイダには掛けない(その取得元の物語を、こちらは決められない)。"""
    if not mock:
        raise Skip("mock の物語(x-mock.catch_at)を話す実装だけ")
    jst = timezone(timedelta(hours=9))

    def at(text):
        return datetime.strptime("2026-" + text, "%Y-%m-%d %H:%M").replace(tzinfo=jst).astimezone(timezone.utc)

    def stamp(moment):
        return moment.strftime("%Y-%m-%dT%H:%M:%SZ")

    p = Provider(command)
    try:
        r = p.hello(1)
        if "result" not in r:
            raise Skip("hello が通らない")
        declared = [d["id"] for d in (p.result("spec").get("data") or {}).get("datasets") or []]
        if "mock.catch.d1" not in declared:
            raise Skip("mock.catch.d1 を宣言していない")
        store = []  # (観測日, 値, 読める最初の時刻, 受け取った順)
        state = {"cursor": None, "last_published": None}

        def pull(moment, ordinary):
            """取得元の今を moment にして、前の続きから1回取り込む。ordinary が偽なら、過去分の取り込み。"""
            p.result("x-mock.catch_at", {"at": stamp(moment)})
            params = {"dataset": "mock.catch.d1"}
            if state["cursor"] is not None:
                params["cursor"] = state["cursor"]
            page = p.result("data.read", params)
            assert page.get("complete") is True and isinstance(page.get("next_cursor"), str), "1回で終わる物語"
            if state["cursor"] is not None:
                again = p.result("data.read", params)
                assert again["rows"] == page["rows"], "同じ cursor で頼めば同じ行(公表が進まない間)"
            for row in page["rows"]:
                assert "fetched_at" not in row and "usable_from" not in row and "batch" not in row, \
                    "受け取った時刻・読んでよい時刻・取り込みの番号は QRP が付ける(プロバイダは付けない)"
                published = row.get("published_at")
                if published is not None:
                    assert RFC3339_Z.match(published), "published_at は UTC の RFC 3339"
                    published = datetime.strptime(published, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
                    assert published <= moment, "公表の時刻は、答えを返す時より先でない"
                    assert state["last_published"] is None or published >= state["last_published"], \
                        "cursor で頼んだ行は、公表の順"
                    state["last_published"] = published
                # 読める最初の時刻(data.md 4.23): ふだんは公表と受け取りの遅い方(公表が無ければ受け取り)、
                # 過去分は公表の時刻(無ければ読まない)。
                if ordinary:
                    usable = max(published, moment) if published is not None else moment
                else:
                    usable = published
                if usable is not None:
                    store.append((row["period"][5:], Decimal(row["fields"]["catch_t"]), usable, len(store)))
            state["cursor"] = page["next_cursor"]
            return page

        def view(moment):
            """時刻 moment の見え方: 観測日ごとに、その時までに読めるようになった最後の1行(同じ時刻は後に受け取った方)。"""
            best = {}
            for period, value, usable, order in store:
                if usable <= moment and (period not in best or (usable, order) > best[period][:2]):
                    best[period] = (usable, order, value)
            return {period: item[2] for period, item in best.items()}

        past = pull(at("03-02 09:00"), ordinary=False)
        undated = [row for row in past["rows"] if "published_at" not in row]
        assert len(undated) == 1 and undated[0]["period"] == "2026-02-26", \
            "公表の時刻が分からない行には、推し量った時刻を付けない"
        checks = {at(when): (when, want) for when, want in CATCH_VIEWS}
        days = ["03-%02d" % day for day in range(2, 11)]
        events = sorted([(at(day + " 17:30"), "pull") for day in days] + [(moment, "view") for moment in checks])
        for moment, kind in events:
            if kind == "pull":
                pull(moment, ordinary=True)
            else:
                when, want = checks[moment]
                got = {k: str(v) for k, v in view(moment).items()}
                assert got == want, "%s の見え方が表と違う: %r(表: %r)" % (when, got, want)
        # 全部取り込んだ後に読み直しても、前の時刻の見え方は変わらない(後からの訂正・受け取りが前の判断を変えない)。
        for moment, (when, want) in checks.items():
            got = {k: str(v) for k, v in view(moment).items()}
            assert got == want, "全部取り込んだ後の %s の見え方が変わった: %r(表: %r)" % (when, got, want)
        p.result("x-mock.catch_at", {"at": None})
        # 期間の端と書き方(PR のレビュー 旧番号 1008): period_from は含み、period_to は含まない。YYYY-MM-DD と往復で
        # 合わない日付(0 埋めが無い・桁が足りない)と、負の cursor は INVALID_PARAMS(曖昧に通して別の行を返さない)。
        def periods(**asked):
            return sorted(row["period"] for row in p.result("data.read", dict(asked, dataset="mock.catch.d1"))["rows"])

        assert periods(period_from="2026-03-05") == ["2026-03-05"] * 3, "period_from の日は含む"
        assert periods(period_from="2026-03-02", period_to="2026-03-03") == ["2026-03-02"] * 2, "period_to の日は含まない"
        assert periods(period_from="2026-03-03", period_to="2026-03-04") == ["2026-03-03"] * 2
        for asked in ({"period_from": "2026-3-2"}, {"period_to": "2026-03-3"}, {"period_from": "26-03-02"},
                      {"period_from": "2026-03-04", "period_to": "2026-03-04"},
                      {"cursor": base64.b64encode(b"-1").decode()}):
            code = (p.call("data.read", dict(asked, dataset="mock.catch.d1")).get("error") or {}).get("code")
            assert code == "INVALID_PARAMS", "%r は INVALID_PARAMS で断る(返ったのは %r)" % (asked, code)
    finally:
        p.close()


CHECKS = [
    ("1 hello(版の交換と PROTOCOL_MISMATCH)", check_hello),
    ("2 spec(必須の欄・三値・error の形)", check_spec),
    ("4 段階(段階1の書き込みは READ_ONLY_STAGE)", check_stage),
    ("9 値の形(10進の文字列・UTCのRFC 3339)", check_reads_and_shapes),
    ("3 冪等と拒否(同じ client_id は1つ)", check_idempotency),
    ("5 約定(fill_id は一意、cursor は不透明)", check_fills),
    ("6 時間切れの後は orders.list で確かめる", check_lost_reply),
    ("8 通知(epoch・seq・重複)", check_events),
    ("11 履歴(datasets の宣言と market.history の行。0.2)", check_history),
    ("12 データ(data.datasets の宣言と data.read の行。0.4)", check_data),
    ("13 公表の遅れ・訂正の物語(読める時刻。0.4、mock だけ)", check_catch_story),
    ("14 銘柄の宣言(instruments の桁・刻み・pip の整合。任意・案)", check_instruments),
    ("7+10 終了(EOF)と標準出力・標準エラー", check_process),
]

# 注文を送る検査(--readonly では流さない)。
WRITES = (check_idempotency, check_fills, check_lost_reply, check_events)


def main(argv):
    # 出力を貼る・ほかの道具に渡す人のために、リダイレクトしても UTF-8(Windows の既定は cp932)。
    # キットの道具(conformance.py・story_check.py・pit_check.py)は同じ書き方でそろえている。
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="backslashreplace")
        except (AttributeError, ValueError):
            pass
    global _TR
    mock = False
    readonly = False
    moded = False
    asked_help = False
    language = "ja"
    args = argv[1:]
    while args:
        if args[0] in ("--help", "-h"):
            asked_help, args = True, args[1:]
        elif args[0] == "--lang" and len(args) > 1:
            language, args = args[1], args[2:]
        elif args[0].startswith("--lang="):
            language, args = args[0][len("--lang="):], args[1:]
        elif args[0] == "--no-secret-probe":
            global PROBE_SECRET
            PROBE_SECRET, args = False, args[1:]
        elif args[0] == "--mock" and not moded:
            mock, moded, args = True, True, args[1:]
        elif args[0] == "--readonly" and not moded:
            readonly, moded, args = True, True, args[1:]
        else:
            break
    if language == "en":
        try:
            catalog = catalog_of("conformance_en")
        except (ImportError, OSError):
            print("--lang en needs conformance_en.py next to conformance.py", file=sys.stderr)
            return 2
        EN_DOC = catalog.EN_DOC
        _TR = catalog.translator()
    elif language != "ja":
        print("--lang is ja or en: %s" % language, file=sys.stderr)
        return 2
    if asked_help:
        # 使い方を聞かれた時は、起動するコマンドとして読まない。使い方を出して成功(0)で終わる。
        print(EN_DOC if language == "en" else __doc__)
        return 0
    if args and args[0].startswith("-") and args[0] != "--":
        # 知らないオプションは、起動するコマンドとして読まない(読むと実行の失敗の traceback で終わる)。
        # 使い方を標準エラーに出して 2 で終わる。起動するコマンドは `--` の後ろに書く。
        if args[0] == "--lang":
            reason = tr("--lang には値(ja か en)が要ります")
        else:
            reason = tr("知らないオプション: %s(起動するコマンドは `--` の後ろに書く)") % args[0]
        print(reason, file=sys.stderr)
        print(EN_DOC if language == "en" else __doc__, file=sys.stderr)
        return 2
    if args and args[0] == "--":
        args = args[1:]
    if not args:
        print(EN_DOC if language == "en" else __doc__)
        return 2
    failed = 0
    declared_only = []  # 宣言の形だけ確認して、実データの検査は流さなかった検査の番号
    for name, check in CHECKS:
        if readonly and check in WRITES:
            print(tr("SKIP  %s  (--readonly: 注文を送る検査は流さない)") % tr(name))
            continue
        del NOTES[:]
        try:
            if readonly and check is check_stage:
                check_stage(args, mock, readonly=True)
            else:
                check(args, mock)
            declared = [text for kind, text in NOTES if kind == "declared"]
            absent = [text for kind, text in NOTES if kind == "none"]
            if declared:
                declared_only.append(name.split()[0])
                print("PART  %s\n      %s" % (tr(name), tr("。").join(tr(text) for text in declared)))
            elif absent:
                print(tr("PASS  %s  (一部は対象なし: %s)") % (tr(name), tr("、").join(tr(text) for text in absent)))
            else:
                print("PASS  " + tr(name))
        except Skip as why:
            print("SKIP  %s  (%s)" % (tr(name), tr(why)))
        except (AssertionError, KeyError, TypeError) as error:
            failed += 1
            print("FAIL  %s\n      %s: %s" % (tr(name), type(error).__name__, tr(error)))
    print("\n%s" % (tr("適合: 落ちた検査 %d 件") % failed if failed else tr("適合: 落ちた検査なし")))
    if declared_only:
        # 失敗ではない(終了コードは変えない)。ただし「全部合格」と読ませない。
        print(tr("ただし実データの検査は未実行: %s(宣言の形だけ確認。行・cursor の検査は --mock の相手でだけ流せる)。"
                 "上の PART の行を見ること") % tr("・").join(declared_only))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
