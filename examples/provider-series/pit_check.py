#!/usr/bin/env python3
"""系列プロバイダーの出力が「未来の情報を混ぜていない」ことを、外から確かめる検査器。標準ライブラリだけ。

story_check.py は QuantsDig の「読み方」(data.md 4.23)の小さな写しで、読み手の決まりを表と比べる物でした。
この検査器は逆に、**プロバイダーが返す行**を標準入出力だけで検査します(provider.md 4.8 の約束)。QuantsDig
本体・Rust・実データは要りません。読み方に依らない次の性質だけを見ます。

  C1 公表時刻 ≦ 取得元の今      どの行も、その呼び出しの時点より後に公表されたことになっていない
  C2 期間を切っても値が変わらない  `period_from`/`period_to` を変えて頼んでも、同じ観測の行は同じ(全期間の最大で割る・後埋め等を検出)
  C3 鍵を絞っても値が変わらない    `entities` を絞っても、残る鍵の行は同じ(鍵の間の標準化・順位を検出)
  C4 今を進めても過去が変わらない  前に見えた行は消えず変わらず、新しく現れた行の公表時刻は前の今より後(黙った書き換え・遡った追加を検出)
  C5 cursor の道と期間の道が一致   cursor の続きは「その後に公表された行」だけ。期間で頼んだ行は cursor で取れる行の部分
  C6 推し量りの疑い(合否にしない)  公表時刻が観測日からの一定の差、または観測の期間が始まる前(推し量って入れた疑い)

入口が無くて確かめられない性質は、合格にせず「未検査」と出します(理由つき)。「全部合格」と「未検査あり」は
終わりの表示も終了コードも別です。

使い方(リポジトリの外から):
    python3 pit_check.py                       # 同じ場所の provider.py(見本)を、物語の時刻で検査する
    python3 pit_check.py --self-test           # 見本をわざと壊して、検査器が必ず食い違いを言うことを見る
    python3 pit_check.py --dry-run ...         # 呼ぶ回数だけを出して、何も呼ばない
    python3 pit_check.py --provider "python3 /path/to/provider.py" \\
        --now-env MY_SOURCE_NOW --now 2026-03-02T00:00:00Z --now 2026-03-05T00:00:00Z \\
        --provider-json /path/to/provider.json
    python3 pit_check.py --lang en             # 出力を英語にする(既定は日本語。行の並びと終了コードは同じ)

  --now-env は、取得元の「今」を決める環境変数の名前(provider-series の README「取得元の『今』を決める入口」)。
  無ければ実時計の検査(C1 と C2・C3・C5a だけ。C4・C5b は --live-wait 秒 を付けた時だけ、時間をあけた2回で)。

終了コード: 0=全部合格(未検査なし)、2=失敗なし・未検査あり(失敗ではないが、先読みが無いとは言えない)、
            1=失敗あり(または --strict で未検査あり)、3=検査を始められない(起動・引数の誤り)。

出力には行の値(`fields`)を出しません。出すのは、検査の名前・行数・鍵(entity)・観測の期間(period)・時刻・
落ちた性質だけです。環境変数の値も出しません(名前だけ)。
"""

import argparse
import json
import os
import re
import shlex
import subprocess
import sys
import threading
import time
from collections import Counter, deque
from datetime import datetime, timedelta, timezone
from decimal import Decimal, InvalidOperation

HERE = os.path.dirname(os.path.abspath(__file__))
JST = timezone(timedelta(hours=9))

# `--lang en` の時は、日本語の文を英語にする関数(pit_check_en.py)。日本語の時は None で、文はそのまま出る。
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


def language_of(argv):
    """`--lang en` / `--lang=en` の値(無ければ ja)。引数の解析より前に、ヘルプの文も英語にするために読む。"""
    for i, word in enumerate(argv):
        if word == "--lang" and i + 1 < len(argv):
            return argv[i + 1]
        if word.startswith("--lang="):
            return word[len("--lang="):]
    return "ja"
SAMPLE_NOWS = ["03-02 09:00", "03-03 17:30", "03-05 17:30", "03-06 17:30", "03-10 17:30"]  # 見本の物語(JST)
CUT_CAP = 6  # C2 で切る場所の数の上限
ENTITY_CAP = 5  # C3 で試す鍵の数の上限
PAGE_CAP = 500


class Stop(Exception):
    """検査を続けられない(呼ぶ回数の上限など)。"""


class ProviderError(Exception):
    def __init__(self, code):
        super().__init__(code)
        self.code = code


def jst(text):
    return datetime.strptime("2026-" + text, "%Y-%m-%d %H:%M").replace(tzinfo=JST).astimezone(timezone.utc)


def stamp(moment):
    return moment.strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_time(text):
    """RFC 3339 の UTC(小数秒可)。読めなければ None。"""
    if not isinstance(text, str) or not text.endswith("Z"):
        return None
    try:
        return datetime.fromisoformat(text[:-1] + "+00:00").astimezone(timezone.utc)
    except ValueError:
        return None


def canon(value):
    """値の比べ方: 10進に読めるなら数として(100 と 100.0 は同じ)、でなければ文字のまま。"""
    if isinstance(value, str):
        try:
            return str(Decimal(value).normalize())
        except InvalidOperation:
            return value
    return value


def row_key(row, with_published=True):
    fields = {k: canon(v) for k, v in sorted((row.get("fields") or {}).items())}
    key = (row.get("entity"), row.get("period"), json.dumps(fields, sort_keys=True))
    return key + (row.get("published_at"),) if with_published else key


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


# ---------------------------------------------------------------------------
# プロバイダーを動かす側
# ---------------------------------------------------------------------------

class Budget:
    """data.read を呼ぶ回数の上限と、呼び出しの間隔(取得元の API の制限・費用のため)。"""

    def __init__(self, max_calls, interval):
        self.max_calls, self.interval, self.calls, self.last = max_calls, interval, 0, None

    def before_call(self):
        if self.calls >= self.max_calls:
            raise Stop(tr("呼ぶ回数の上限 %d に達したので止めました(--max-calls で変えられる)") % self.max_calls)
        if self.interval and self.last is not None:
            wait = self.interval - (time.monotonic() - self.last)
            if wait > 0:
                time.sleep(wait)
        self.calls += 1
        self.last = time.monotonic()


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
PIECE = 6           # 値が長い時、先頭と末尾のこの文字数だけが混ざっていても伏せる
PIECE_FROM = 12     # 値がこの長さ以上で、空白・/・:・\ を含まない時(鍵らしい値)だけ。パスや URL の値の一部は、普通の文に出やすい
TAIL_LINES = 5      # 起動できなかった時に出す、標準エラーの最後の行数
TAIL_WIDTH = 200    # 1行に出す長さの上限(超えた分は切る)
ENDED = []          # 答えずに終わったプロバイダー(最後の1つ。標準エラーを出すために覚える)


def secret_pieces(env):
    """標準エラーに混ざったら行を伏せる文字列: 渡した環境変数の値(3文字以上)と、鍵らしい長い値の先頭・末尾の一部。"""
    pieces = []
    for name, value in env.items():
        if name in ("PATH", "SystemRoot"):
            continue
        if len(value) >= 3:
            pieces.append(value)
        if len(value) >= PIECE_FROM and not re.search(r"[\s/:\\]", value):
            pieces += [value[:PIECE], value[-PIECE:]]
    return pieces


class ProcessClient:
    """プロバイダーを1つ起動して、1行1JSON で頼む。環境は空にして、PATH などと渡すと決めた変数だけを渡す。"""

    def __init__(self, command, env, budget):
        self.budget = budget
        self.env_values = secret_pieces(env)  # 標準エラーに値(の一部)が混ざっていたら伏せるため(値は出さない)
        self.proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     env=env, text=True, encoding="utf-8", errors="replace")
        self.tail = deque(maxlen=50)
        self.drain = threading.Thread(target=self._drain, daemon=True)  # 溜めずに読み続ける(詰まって固まらないように)
        self.drain.start()
        self.next_id = 0
        self.call("hello", {"protocol": {"min": "0.1", "max": "0.4"}}, counted=False)

    def _drain(self):
        try:
            for line in self.proc.stderr:
                self.tail.append(line)
        except (OSError, ValueError):
            pass

    def stderr_lines(self):
        """標準エラーの最後の数行。鍵が混ざりうる行(秘密らしい語、渡した環境変数の値)は中身を出さない。"""
        shown = []
        for line in list(self.tail)[-TAIL_LINES:]:
            text = "".join(c if c.isprintable() or c == "\t" else "?" for c in line.rstrip("\r\n"))
            if SECRET_WORDS.search(text) or any(v in text for v in self.env_values):
                text = tr("(秘密らしい語か、渡した環境変数の値(の一部)を含むので、この行は出さない)")
            shown.append(text if len(text) <= TAIL_WIDTH else text[:TAIL_WIDTH] + tr("…(長いので切った)"))
        return shown

    def call(self, method, params, counted=True):
        if counted:
            self.budget.before_call()
        self.next_id += 1
        self.proc.stdin.write(json.dumps({"id": self.next_id, "method": method, "params": params}) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            try:
                self.proc.wait(timeout=2)  # 終わった直後の標準エラーまで読めるように、少しだけ待つ
            except subprocess.TimeoutExpired:
                pass
            self.drain.join(timeout=1)
            ENDED[:] = [self]
            raise Stop(tr("プロバイダーが答えずに終わりました(%s)") % method)
        reply = json.loads(line)
        if "error" in reply:
            raise ProviderError(str(reply["error"].get("code")))
        return reply["result"]

    def close(self):
        try:
            self.call("shutdown", {}, counted=False)
        except (Stop, ProviderError, OSError, ValueError):
            pass
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            self.proc.kill()


def show_usability():
    """「検査の失敗なし」と「過去の試算で使える」は別のこと。公表時刻の無い行の数と、その行がどう読まれるかを言う。
    合否・終了コードは変えない(事実の表示だけ。公表の遅れの推定はしない)。"""
    stamped, unstamped = PUB["stamped"], PUB["unstamped"]
    if stamped is None:
        return
    print(tr("\n# 過去の試算で使えるか(上の合否とは別。最後に全期間を読んだ答え %d 行について)") % (stamped + unstamped))
    print(tr("  公表時刻つき %d 行・公表時刻なし %d 行") % (stamped, unstamped))
    if unstamped == 0:
        if stamped:
            print(tr("  どの行も公表時刻を持つ。過去分として取り込んでも、その公表時刻から、時点を指定した読みに出る"
                     "(公表時刻が取得元の事実かは、この検査では分からない。C6 の行を見る)"))
        return
    if stamped == 0:
        print(tr("  公表時刻つきの行が1行も無い。"))
    print(tr("  - 公表時刻の無い行は、過去分として取り込む場合(最初の取り込みが最後まで届く前の行、期間を指定して読み直した行)、"
             "保存されても、時点を指定した読み(QQL の as_of、Strategy の import alt)には出ない"))
    print(tr("  - 取り込みが一度最後まで届いた後に、続けて取る行は、取り込んだ時刻から読める(この行まで使えないという意味ではない)"))
    print(tr("  - 公表時刻が分かるなら published_at に入れる。分からないなら、推し量って入れない(provider.md 4.8)"))


def show_name_note():
    """名前に - があると、取り込み先の名前も - を含み、Strategy の import alt には書けない(QQL の series_rows は読める)。
    事実の表示だけ。合否・終了コードは変えない。"""
    name = SPEC.get("provider")
    if isinstance(name, str) and "-" in name:
        print(tr("\n# import alt で使えるか(上の合否とは別)"))
        print(tr("  プロバイダーの名前 %s に - がある。取り込み先の名前も - を含み、Strategy の import alt には書けない"
                 "(QQL の series_rows は読める)。import alt で使うなら、- を使わず _ の名前にする(手引き 3.)") % name)


def show_stderr_tail():
    """答えずに終わったプロバイダーの、標準エラーの最後の数行(起動できなかった理由は、ここに出ることが多い)。"""
    if not ENDED:
        return
    lines = ENDED[0].stderr_lines()
    if lines:
        print(tr("プロバイダーの標準エラーの最後の %d 行(秘密らしい語・渡した環境変数の値(の一部)を含む行は出さない。ほかの行も、貼る前に秘密が残っていないか見てください):") % len(lines), file=sys.stderr)
        for line in lines:
            print("  " + line, file=sys.stderr)
    else:
        print(tr("プロバイダーは標準エラーに何も書かずに終わりました(起動コマンド・パス・必要な環境変数(--env-pass)を確かめてください)"), file=sys.stderr)


class Mutant:
    """検出力の確かめ用: 本物のプロバイダーの答えを、わざと壊す(--self-test だけが使う)。"""

    def __init__(self, inner, mode, now):
        self.inner, self.mode, self.now = inner, mode, now

    def call(self, method, params, counted=True):
        if method != "data.read":
            return self.inner.call(method, params, counted)
        two = self.mode in ("two", "cross", "ignore")
        asked = dict(params)
        entities = asked.pop("entities", None) if two else None
        if self.mode == "ignore":  # 期間も鍵も見ない(4.8 では任意の引数なので、仕様どおりの実装)
            entities = None
            asked.pop("period_from", None)
            asked.pop("period_to", None)
        result = dict(self.inner.call(method, asked, counted))
        rows = [dict(r, fields=dict(r["fields"])) for r in result["rows"]]
        if two:  # 鍵を2つにする(2つ目は値が違う作りもの)
            rows += [dict(r, entity="XB-PORT", fields={k: str(Decimal(v) + 7) for k, v in r["fields"].items()})
                     for r in rows]
            if entities is not None:
                rows = [r for r in rows if r["entity"] in entities]
        if self.mode == "future":  # 公表の時刻を2日先へ
            for r in rows:
                if "published_at" in r:
                    r["published_at"] = stamp(parse_time(r["published_at"]) + timedelta(days=2))
        elif self.mode == "range_max" or self.mode == "cross":  # 答えの中の最大で割る
            top = max((Decimal(r["fields"]["catch_t"]) for r in rows), default=None)
            for r in rows:
                r["fields"]["catch_t"] = str((Decimal(r["fields"]["catch_t"]) / top).quantize(Decimal("0.000001")))
        elif self.mode == "overwrite":  # 訂正を新しい行にせず、古い行を消す
            last = {}
            for i, r in enumerate(rows):
                last[(r["entity"], r["period"])] = i
            rows = [r for i, r in enumerate(rows) if last[(r["entity"], r["period"])] == i]
        elif self.mode == "retro" and self.now is not None and self.now >= jst("03-05 17:30"):
            extra = {"entity": "XA-PORT", "period": "2026-03-01", "fields": {"catch_t": "90"},
                     "published_at": stamp(jst("03-01 10:00"))}
            low, high = params.get("period_from"), params.get("period_to")
            if (low is None or extra["period"] >= low) and (high is None or extra["period"] < high):
                rows.append(extra)
        elif self.mode == "guess":  # 公表時刻を、観測日の終わり(JST)で埋める
            for r in rows:
                day = datetime.strptime(r["period"], "%Y-%m-%d").replace(hour=23, minute=59, second=59, tzinfo=JST)
                r["published_at"] = stamp(day.astimezone(timezone.utc))
        result["rows"] = rows
        return result

    def close(self):
        self.inner.close()


class Target:
    def __init__(self, command, now_env, passed, budget, mutant=None):
        self.command, self.now_env, self.passed, self.budget, self.mutant = command, now_env, passed, budget, mutant

    def open(self, now):
        env = {name: os.environ[name] for name in self.passed if name in os.environ}
        if now is not None and self.now_env:
            env[self.now_env] = stamp(now)
        client = ProcessClient(self.command, env, self.budget)
        return Mutant(client, self.mutant, now) if self.mutant else client


def base_env_names():
    names = ["PATH"]
    if os.name == "nt":
        names += ["SystemRoot"]
    return names


# ---------------------------------------------------------------------------
# 読み出し
# ---------------------------------------------------------------------------

PUB = {"stamped": None, "unstamped": None}  # 最後に全期間を読んだ答えの、公表時刻つきの行数と、公表時刻の無い行数
FORM = {"count": 0, "messages": [], "outside": 0}  # 本体が断る答えの数と最初の数件の理由、頼んだ期間の外の行を返した答えの数


def form_of(result, asked):
    """読んだ答え1回分を、本体が受け入れる形か見る(断る答えを含む取り込みの1まとまりは、1行も取り込まれない)。
    頼んだ期間の外の行だけは別に数える: 本体は期間を指定して読む時(手での読み直し・cursor のない続き)にだけ断り、
    期間を付けない取り込みは通すので、落ちにはせず注意にする。"""
    dated = DATASET.get("period_kind", "date") == "date"
    problem = service_page_problem(result, dated, DATASET.get("fields", []))
    if problem is not None:
        FORM["count"] += 1
        if len(FORM["messages"]) < 3:
            FORM["messages"].append(tr(problem[0]) % problem[1])
    elif service_page_problem(result, dated, DATASET.get("fields", []), (asked.get("period_from"), asked.get("period_to"))) is not None:
        FORM["outside"] += 1


def read_pages(client, params):
    """data.read を `complete` まで繰り返す。(行, 最後の next_cursor, 最初の答えに next_cursor があったか)。"""
    rows, cursor, had = [], None, None
    for _ in range(PAGE_CAP):
        asked = dict(params)
        if cursor is not None:
            asked["cursor"] = cursor
        result = client.call("data.read", asked)
        form_of(result, asked)
        if had is None:
            had = bool(result.get("next_cursor"))
        rows += result["rows"]
        nxt = result.get("next_cursor")
        if result.get("complete") or not nxt:
            return rows, nxt, had
        cursor = nxt
    raise Stop(tr("ページが %d を超えても終わりません") % PAGE_CAP)


class Snapshot:
    def __init__(self, label, now, start, end, rows, cursor, has_cursor):
        self.label, self.now, self.start, self.end = label, now, start, end
        self.rows, self.cursor, self.has_cursor = rows, cursor, has_cursor


def describe(keys, limit=3):
    """落ちた行を、鍵・観測の期間・公表時刻だけで言う(値は出さない)。"""
    shown = [tr("(%s, %s, 公表 %s)") % (k[0], k[1], k[3] if len(k) > 3 else "-") for k in list(keys)[:limit]]
    return ", ".join(shown) + (tr(" ほか") if len(keys) > limit else "")


def outside_period(rows, kind, low, high):
    """頼んだ期間の外の行(期間の引数を見ないプロバイダーは、外の行も返す)。"""
    lo, hi = period_value(kind, low), period_value(kind, high)
    return [r for r in rows if not (lo <= period_value(kind, r["period"]) < hi)]


def compare(a_rows, b_rows, with_published=True):
    a, b = Counter(row_key(r, with_published) for r in a_rows), Counter(row_key(r, with_published) for r in b_rows)
    return list((a - b).elements()), list((b - a).elements())  # (a だけ, b だけ)


# ---------------------------------------------------------------------------
# 検査
# ---------------------------------------------------------------------------

class Report:
    def __init__(self):
        self.items = []  # (id, 状態, 文)

    def add(self, cid, state, text):
        self.items.append((cid, state, text))
        mark = {"PASS": tr("合格  "), "FAIL": tr("失敗  "), "UNTESTED": tr("未検査"), "NOTE": tr("注意  ")}[state]
        print("%s %s %s" % (mark, cid, text))

    def count(self, state):
        return sum(1 for item in self.items if item[1] == state)

    def failed_ids(self):
        return {cid for cid, state, _ in self.items if state == "FAIL"}

    def untested_ids(self):
        return {cid for cid, state, _ in self.items if state == "UNTESTED"}

    def noted_ids(self):
        return {cid for cid, state, _ in self.items if state == "NOTE"}


def period_succ(kind, text):
    if kind == "date":
        return (datetime.strptime(text, "%Y-%m-%d") + timedelta(days=1)).strftime("%Y-%m-%d")
    moment = parse_time(text)
    if moment is None:
        raise ValueError(text)
    return stamp(moment + timedelta(seconds=1))


def period_value(kind, text):
    return datetime.strptime(text, "%Y-%m-%d") if kind == "date" else parse_time(text)


def run_checks(target, nows, live_wait, report, quiet_untested=False):
    FORM.update(count=0, messages=[], outside=0)
    PUB.update(stamped=None, unstamped=None)
    # 取得元の今の並び(固定の入口がある時)。無ければ実時計の1回(または時間をあけた2回)。
    fixture = target.now_env is not None
    schedule = list(nows) if fixture else [None] + ([None] if live_wait > 0 else [])
    snaps, clients = [], []
    for k, now in enumerate(schedule):
        if not fixture and k == 1:
            time.sleep(live_wait)
        client = target.open(now)
        start = datetime.now(timezone.utc)
        rows, cursor, has_cursor = read_pages(client, {"dataset": DATASET["id"]})
        end = datetime.now(timezone.utc)
        snaps.append(Snapshot(tr("今=%s") % (stamp(now) if now else tr("実時計 %s") % stamp(start)), now or start, start, end,
                              rows, cursor, has_cursor))
        clients.append(client)
        print(tr("  読んだ: %s  行数 %d") % (snaps[-1].label, len(rows)))

    kind = DATASET["period_kind"]
    # C0
    refused = DATASET.get("refused")
    if refused:
        report.add("C0", "FAIL", tr("QuantsDig はこの dataset を使わない(%s): %s") % (refused[0], tr(refused[1]) % refused[2]))
    elif FORM["count"]:
        report.add("C0", "FAIL", tr("QuantsDig が断る答えがある(%d 回。その答えを含む取り込みの1まとまり(最大20回の data.read)の行は、1行も取り込まれない。502 PROVIDER_BAD_ANSWER): %s") % (
            FORM["count"], "; ".join(FORM["messages"])))
    else:
        report.add("C0", "PASS", tr("宣言は QuantsDig が使う形で、読んだ答え(%d 時点)の形も QuantsDig が受け入れる") % len(snaps))
    if DATASET["storable"].startswith("NO:"):
        report.add("C0", "NOTE", tr("terms.storable は %s と読まれ、QuantsDig はこの dataset の取り込みを断る(409 TERMS_NOT_STORABLE)。"
                                   "取り込ませるには YES か CONDITIONAL と宣言する(宣言は、読んだ規約の事実で決める)") % DATASET["storable"][3:])
    reported = FORM["count"]
    # C1
    bad = []
    for snap in snaps:
        limit = snap.now if fixture else snap.end + timedelta(seconds=2)
        for r in snap.rows:
            moment = parse_time(r.get("published_at")) if "published_at" in r else snap.now
            if moment is None or moment > limit:
                bad.append((r.get("entity"), r.get("period"), "-", r.get("published_at")))
    if bad:
        report.add("C1", "FAIL", tr("公表時刻が取得元の今(または呼び出しの時点)より後の行、または読めない時刻 %d 行: %s") % (len(bad), describe(bad)))
    else:
        report.add("C1", "PASS", tr("どの行の公表時刻も、取得元の今より後ではない(%d 時点・のべ %d 行)") % (len(snaps), sum(len(s.rows) for s in snaps)))

    last = snaps[-1]
    entities = sorted({r["entity"] for r in last.rows})
    periods = sorted({r["period"] for r in last.rows})

    # 期間・鍵で頼む検査のための準備
    def period_read(client, low, high, ents=None):
        params = {"dataset": DATASET["id"], "period_from": low, "period_to": high}
        if ents is not None:
            params["entities"] = ents
        return read_pages(client, params)[0]

    full = None
    why = None
    if len(periods) < 2:
        why = tr("観測の期間が2つ未満(切り詰めて比べられない)")
    else:
        try:
            lo, hi = periods[0], period_succ(kind, periods[-1])
            full = period_read(clients[-1], lo, hi)
        except ProviderError as error:
            why = tr("期間で頼めない(%s)") % error.code
        except (ValueError, TypeError):
            why = tr("観測の期間の形が読めない(%s)") % kind

    # C2
    if full is None:
        report.add("C2", "UNTESTED", why)
    else:
        picks = periods[1:]
        if len(picks) > CUT_CAP:
            step = (len(picks) - 1) / (CUT_CAP - 1)
            picks = sorted({picks[round(i * step)] for i in range(CUT_CAP)})
        problems = []
        ignored = False
        try:
            for cut in picks:
                part = period_read(clients[-1], lo, cut)
                if outside_period(part, kind, lo, cut):
                    ignored = True
                    break
                want = [r for r in full if period_value(kind, r["period"]) < period_value(kind, cut)]
                x, y = compare(part, want)
                if x or y:
                    problems.append(tr("期間の終わりを %s にすると、全期間で頼んだ答えの同じ範囲と %d 行違う: %s") % (cut, len(x) + len(y), describe(x + y)))
                part = period_read(clients[-1], cut, hi)
                if outside_period(part, kind, cut, hi):
                    ignored = True
                    break
                want = [r for r in full if period_value(kind, r["period"]) >= period_value(kind, cut)]
                x, y = compare(part, want)
                if x or y:
                    problems.append(tr("期間の始めを %s にすると、全期間で頼んだ答えの同じ範囲と %d 行違う: %s") % (cut, len(x) + len(y), describe(x + y)))
        except ProviderError as error:
            problems = None
            report.add("C2", "UNTESTED", tr("期間で頼むと断られた(%s)") % error.code)
        if ignored:
            report.add("C2", "UNTESTED", tr("period_from・period_to を見ていない(頼んだ期間の外の行も返す。4.8 では任意の引数なので失敗ではない)"))
        elif problems is not None:
            if problems:
                report.add("C2", "FAIL", "; ".join(problems[:3]))
            else:
                report.add("C2", "PASS", tr("期間の始め・終わりを %d か所で切っても、同じ観測の行は変わらない(のべ %d 行を比べた)") % (len(picks), len(full)))

    # C3
    if full is None:
        report.add("C3", "UNTESTED", why)
    elif len(entities) < 2:
        report.add("C3", "UNTESTED", tr("鍵が1つだけ(絞って比べられない)"))
    else:
        problems = []
        ignored = False
        try:
            for e in entities[:ENTITY_CAP]:
                part = period_read(clients[-1], lo, hi, [e])
                if any(r["entity"] != e for r in part):
                    ignored = True
                    break
                x, y = compare(part, [r for r in full if r["entity"] == e])
                if x or y:
                    problems.append(tr("鍵を %s だけに絞ると、全部の鍵で頼んだ答えの同じ鍵と %d 行違う: %s") % (e, len(x) + len(y), describe(x + y)))
        except ProviderError as error:
            problems = None
            report.add("C3", "UNTESTED", tr("鍵を絞って頼むと断られた(%s)") % error.code)
        if ignored:
            report.add("C3", "UNTESTED", tr("entities を見ていない(頼んでいない鍵の行も返す。4.8 では任意の引数なので失敗ではない)"))
        elif problems is not None:
            if problems:
                report.add("C3", "FAIL", "; ".join(problems[:3]))
            else:
                report.add("C3", "PASS", tr("鍵を1つずつに絞っても(%d 鍵)、同じ鍵の行は変わらない") % min(len(entities), ENTITY_CAP))

    # C4
    if len(snaps) < 2:
        report.add("C4", "UNTESTED", tr("今を進める入口が無い(--now-env と --now を2つ以上)か、--live-wait が無い"))
    else:
        problems = []
        for a, b in zip(snaps, snaps[1:]):
            gone, new = compare(a.rows, b.rows)  # a だけ=消えた/変わった、b だけ=新しい
            if gone:
                problems.append(tr("%s から %s で、前に見えた行が消えた・変わった %d 行: %s") % (a.label, b.label, len(gone), describe(gone)))
            since = a.now if fixture else a.start  # 前の今(実時計の時は、前の読みを始めた時刻)
            early = [k for k in new if k[3] is not None and (parse_time(k[3]) is None or parse_time(k[3]) <= since)]
            if early:
                problems.append(tr("%s で新しく現れた行のうち、公表時刻が前の今 %s 以前のもの %d 行(遡って足された): %s") % (b.label, stamp(since), len(early), describe(early)))
        if problems:
            report.add("C4", "FAIL", "; ".join(problems[:3]))
        else:
            report.add("C4", "PASS", tr("今を %d 回進めても、前に見えた行は消えず変わらず、新しい行の公表は前の今より後") % (len(snaps) - 1))

    # C5
    if not last.has_cursor:
        report.add("C5", "UNTESTED", tr("cursor を返さないプロバイダー(期間の道だけ)"))
    else:
        parts = []
        if full is not None:
            # 期間の答えの行は、cursor で取れる行の部分で、同じ観測の最新の値が同じ
            extra = [k for k in (Counter(row_key(r) for r in full) - Counter(row_key(r) for r in last.rows)).elements()]
            newest = {}
            for r in last.rows:
                newest[(r["entity"], r["period"])] = row_key(r, False)
            newest_p = {}
            for r in full:
                newest_p[(r["entity"], r["period"])] = row_key(r, False)
            differ = [k for k in newest_p if newest.get(k) != newest_p[k]]
            if extra:
                parts.append(tr("期間で頼むと出るが cursor では取れない行 %d 行: %s") % (len(extra), describe(extra)))
            if differ:
                parts.append(tr("同じ観測の最新の値が cursor の道と期間の道で違う %d 件: %s") % (len(differ), describe([(e, p, "-") for e, p in differ])))
        resumed = 0
        why_b = None
        if len(snaps) >= 2 and fixture:
            for k in range(len(snaps) - 1):
                a, b = snaps[k], snaps[k + 1]
                if not a.cursor:
                    continue
                try:
                    got = clients[k + 1].call("data.read", {"dataset": DATASET["id"], "cursor": a.cursor})["rows"]
                except ProviderError as error:
                    why_b = tr("前の cursor を次の今で使うと断られた(%s)") % error.code
                    break
                _, new = compare(a.rows, b.rows)
                x, y = compare(got, [{"entity": k_[0], "period": k_[1], "fields": json.loads(k_[2]), "published_at": k_[3]} for k_ in new])
                resumed += 1
                if x or y:
                    parts.append(tr("%s の cursor で %s から頼むと、その間に増えた行と %d 行違う: %s") % (a.label, b.label, len(x) + len(y), describe(x + y)))
        if parts:
            report.add("C5", "FAIL", "; ".join(parts[:3]))
        else:
            tested = []
            if full is not None:
                tested.append(tr("期間の道が cursor の道の部分(最新の値も同じ)"))
            if resumed:
                tested.append(tr("cursor の続き %d 回が、その間に増えた行だけ") % resumed)
            if tested:
                report.add("C5", "PASS", tr("、").join(tested))
            else:
                report.add("C5", "UNTESTED", why_b or why or tr("比べる相手が無い(期間の道も、今を進める入口も無い)"))

    # C6(合否にしない)
    stamped = [r for r in last.rows if r.get("published_at")]
    PUB.update(stamped=len(stamped), unstamped=len(last.rows) - len(stamped))
    if len(stamped) < 3:
        report.add("C6", "UNTESTED", tr("公表時刻つきの行が3行未満(推し量りの疑いを見られない)"))
    else:
        notes = []
        offsets = set()
        before = 0
        for r in stamped:
            moment, start = parse_time(r["published_at"]), None
            try:
                start = period_value(kind, r["period"])
            except (ValueError, TypeError):
                continue
            if moment is None or start is None:
                continue
            if kind == "date":
                start = start.replace(tzinfo=JST if DATASET.get("zone") in (None, "Asia/Tokyo") else timezone.utc).astimezone(timezone.utc)
            else:
                start = start.replace(tzinfo=timezone.utc)
            offsets.add(moment - start)
            before += moment < start
        if len(offsets) == 1:
            notes.append(tr("全部の行で、公表時刻が観測の期間の始めから同じ差(%s)で、取得元の公表の時刻をそのまま持つとは考えにくい") % next(iter(offsets)))
        if before:
            notes.append(tr("観測の期間が始まる前に公表したことになっている行が %d 行") % before)
        if notes:
            report.add("C6", "NOTE", tr("推し量りの疑い: ") + "; ".join(notes) + tr("(provider.md 4.8: 公表時刻が分からない行は入れない。疑いで、失敗にはしない。取得元が「毎日この時刻に公表する」と文書で約束しているなら問題ありません)"))
        else:
            report.add("C6", "PASS", tr("推し量りの疑いは見つからない(公表時刻つき %d 行)") % len(stamped))

    if FORM["outside"]:
        report.add("C0", "NOTE", tr("期間を頼んだ答えに、頼んだ期間の外の行を返した回がある(%d 回)。期間を付けない取り込みは通るが、"
                                   "QuantsDig が期間を指定して読む時(手での読み直し、cursor のないプロバイダーの続き)は、その答えを含む取り込みの1まとまり(最大20回の data.read)の行を1行も取り込まず断る") % FORM["outside"])
    if FORM["count"] > reported and not refused:
        report.add("C0", "FAIL", tr("期間・鍵を絞って頼んだ答えにも、QuantsDig が断る物がある(%d 回): %s") % (
            FORM["count"] - reported, "; ".join(FORM["messages"])))
    for client in clients:
        client.close()


DATASET = {}


def discover(target, now, report=None):
    client = target.open(now)
    try:
        spec = client.call("spec", {}, counted=False)
    finally:
        client.close()
    SPEC.update(provider=(spec.get("provider") or {}).get("name"), data=spec.get("data") or {}, spec=spec)
    datasets = [d for d in (spec.get("data") or {}).get("datasets", [])
                if isinstance(d, dict) and d.get("shape") == "series" and isinstance(d.get("id"), str)]
    return datasets


SPEC = {}


def declare(d):
    """見つけた dataset の宣言を DATASET に写し、本体が使わないかも見る。"""
    DATASET.update(id=d["id"], period_kind=(d.get("period") or {}).get("kind", "date"), zone=(d.get("period") or {}).get("zone"))
    DATASET["fields"] = [(f["name"], f["type"]) for f in d.get("fields") or []
                         if isinstance(f, dict) and isinstance(f.get("name"), str) and isinstance(f.get("type"), str)]
    DATASET["refused"] = None
    DATASET["storable"] = service_storable(d, SPEC["data"], SPEC["spec"])
    if isinstance(SPEC.get("provider"), str):  # 名前が文字列でない spec は読めない(別の所で止まる)
        verdict, reason, shown = service_declaration(SPEC["provider"], SPEC["data"], d)
        if verdict not in ("used", "ACCESS_NOT_GRANTED"):
            DATASET["refused"] = (verdict, reason, shown)


def plan_calls(count_nows, fixture, live_wait):
    """実行前に出す呼び出し回数。最少は確実に呼ぶ回数、上限はページ・切る場所の最大の見積り(ページが増えれば超える)。"""
    snaps = count_nows if fixture else (2 if live_wait > 0 else 1)
    low = snaps + 1 + 2 + (snaps - 1 if fixture else 0)
    high = snaps + 1 + 2 * CUT_CAP * 2 + ENTITY_CAP + (snaps - 1 if fixture else 0)
    return snaps, low, high


EXPECT = [  # (壊し方, 名前, 失敗するはずの検査, 注意が出るはずの検査)
    ("future", "公表の時刻を未来へずらす", "C1", None),
    ("range_max", "値を答えの中の最大で割る", "C2", None),
    ("overwrite", "訂正を新しい行にせず古い行を消す", "C4", None),
    ("retro", "後から、前の今より前に公表した行を足す", "C4", None),
    ("cross", "2つの鍵をまとめた最大で割る", "C3", None),
    ("guess", "公表時刻を観測日の終わりで埋める", None, "C6"),
]
IGNORE = ("ignore", "期間も鍵も見ない(任意の引数を無視する正しい実装)")


def self_test(args, passed):
    print(tr("# 検出力の確かめ: 見本をわざと壊して、検査器が食い違いを言うか見る"))
    ok = True
    budget = Budget(10 ** 6, 0)
    d = discover(Target(args.command, args.now_env, passed, budget), jst(SAMPLE_NOWS[0]))[0]
    declare(d)
    nows = [jst(t) for t in SAMPLE_NOWS]
    runs = [("two", tr("壊さない(鍵を2つにしただけ)"), None, None)] + [(m, n, f, w) for m, n, f, w in EXPECT]
    for mode, name, must_fail, must_note in runs:
        print("\n== %s" % tr(name))
        target = Target(args.command, args.now_env, passed, budget, mutant=mode)
        report = Report()
        run_checks(target, nows, 0, report)
        if must_fail:
            hit = must_fail in report.failed_ids()
        elif must_note:  # 疑いの注意が出ること(ほかの検査が一緒に落ちるのは構わない)
            hit = must_note in report.noted_ids()
        else:
            hit = not report.failed_ids()
        print("-> %s" % (tr("期待どおり") if hit else tr("期待と違う(検査器が見逃した、または誤検出)")))
        ok &= hit
    print("\n== %s" % tr(IGNORE[1]))
    report = Report()
    run_checks(Target(args.command, args.now_env, passed, budget, mutant=IGNORE[0]), nows, 0, report)
    hit = not report.failed_ids() and {"C2", "C3"} <= report.untested_ids()
    print("-> %s" % (tr("期待どおり(失敗にせず、C2・C3 は未検査)") if hit else tr("期待と違う(誤検出、または見逃し)")))
    ok &= hit
    print(tr("\n== 壊さない見本(鍵は1つ)"))
    report = Report()
    run_checks(Target(args.command, args.now_env, passed, budget), nows, 0, report)
    hit = not report.failed_ids() and report.count("PASS") >= 4
    print("-> %s" % (tr("期待どおり") if hit else tr("期待と違う")))
    ok &= hit
    print(tr("\n結果: %s") % (tr("全部期待どおり(検査器は壊した見本を見逃さない)") if ok else tr("期待と違う所があります")))
    return 0 if ok else 1


def main():
    # 出力を貼る・ほかの道具に渡す人のために、リダイレクトしても UTF-8(Windows の既定は cp932)。
    # キットの道具(conformance.py・story_check.py・pit_check.py)は同じ書き方でそろえている。
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="backslashreplace")
        except (AttributeError, ValueError):
            pass
    global _TR
    doc = {}  # `--lang en` の時だけ、英語の説明を --help の末尾に付ける
    if language_of(sys.argv[1:]) == "en":
        try:
            catalog = catalog_of("pit_check_en")
        except (ImportError, OSError):
            print("--lang en needs pit_check_en.py next to pit_check.py", file=sys.stderr)
            return 3
        _TR = catalog.translator()
        doc = {"epilog": catalog.EN_DOC, "formatter_class": argparse.RawDescriptionHelpFormatter}
    ap = argparse.ArgumentParser(description=tr("系列プロバイダーの出力に未来の情報が混ざっていないかを外から検査する"), **doc)
    ap.add_argument("--lang", choices=["ja", "en"], default="ja", help=tr("出力の言語(既定は ja)"))
    ap.add_argument("--provider", default=None, help=tr("プロバイダーの起動コマンド(1つの文字列。空白を含むパスは引用符で)"))
    ap.add_argument("--dataset", default=None, help=tr("検査する dataset の id(無ければ、宣言の最初の series)"))
    ap.add_argument("--now-env", default=None, help=tr("取得元の今を決める環境変数の名前(見本は STORY_NOW)"))
    ap.add_argument("--now", action="append", default=[], help=tr("取得元の今(UTC の RFC 3339。時刻の順に2つ以上)"))
    ap.add_argument("--live-wait", type=float, default=0, help=tr("実時計の検査で、2回目を読むまで待つ秒数(C4・C5b を見る)"))
    ap.add_argument("--provider-json", default=None, help=tr("provider.json の path。env_pass の変数だけを検査の相手に渡す"))
    ap.add_argument("--env-pass", action="append", default=[], help=tr("プロバイダーに渡す環境変数の名前(値は表示しない)"))
    ap.add_argument("--max-calls", type=int, default=100, help=tr("data.read を呼ぶ回数の上限(超えたら止める)"))
    ap.add_argument("--interval", type=float, default=0, help=tr("data.read の呼び出しの間隔(秒)"))
    ap.add_argument("--dry-run", action="store_true", help=tr("呼ぶ回数だけを出して終わる(プロバイダーは spec だけ呼ぶ)"))
    ap.add_argument("--strict", action="store_true", help=tr("未検査があれば失敗(終了コード 1)にする"))
    ap.add_argument("--self-test", action="store_true", help=tr("見本をわざと壊して、検査器の検出力を確かめる"))
    args = ap.parse_args()

    sample = args.provider is None
    if args.provider:
        command = shlex.split(args.provider, posix=os.name != "nt")
        if os.name == "nt":  # posix でない読み方は引用符を残すので、語の両端の "" を外す
            command = [t[1:-1] if len(t) >= 2 and t[0] == t[-1] == '"' else t for t in command]
    else:
        command = [sys.executable, "-B", os.path.join(HERE, "provider.py")]
    args.command = command
    if sample and args.now_env is None:
        args.now_env = "STORY_NOW"
    passed = base_env_names() + list(args.env_pass)
    if args.provider_json:
        try:
            passed += list(json.load(open(args.provider_json, encoding="utf-8")).get("env_pass") or [])
        except (OSError, ValueError):
            print(tr("provider.json を読めません"), file=sys.stderr)
            return 3
    passed = list(dict.fromkeys(passed))
    if args.now_env:
        passed = [name for name in passed if name != args.now_env]

    if args.self_test:
        if not sample:
            print(tr("--self-test は同じ場所の見本(provider.py)でだけ動きます"), file=sys.stderr)
            return 3
        return self_test(args, passed)

    if sample and not args.now:
        nows = [jst(t) for t in SAMPLE_NOWS]
    else:
        nows = [parse_time(t) for t in args.now]
        if any(n is None for n in nows):
            print(tr("--now は 2026-03-05T00:00:00Z の形(UTC)です"), file=sys.stderr)
            return 3
        if nows != sorted(nows):
            print(tr("--now は時刻の順に並べてください"), file=sys.stderr)
            return 3
    fixture = args.now_env is not None
    if fixture and len(nows) < 1:
        print(tr("--now-env には --now(2つ以上が望ましい)が要ります"), file=sys.stderr)
        return 3

    budget = Budget(args.max_calls, args.interval)
    target = Target(command, args.now_env, passed, budget)
    print(tr("# 検査の相手: %s") % (tr("同じ場所の見本 provider.py") if sample else tr("指定のプロバイダー(%d 語のコマンド)") % len(command)))
    print(tr("# プロバイダーに渡す環境変数(名前だけ): %s") % (", ".join(passed + ([args.now_env] if args.now_env else []))))
    try:
        datasets = discover(target, nows[0] if fixture else None)
    except (Stop, ProviderError, OSError, ValueError) as error:
        what = error if not isinstance(error, OSError) else type(error).__name__
        if isinstance(error, OSError) and command:
            what += tr("(起動しようとした物: %s。引用符・パスを確かめてください)") % os.path.basename(command[0])
        print(tr("プロバイダーを起動できません: %s") % tr(what), file=sys.stderr)
        show_stderr_tail()
        return 3
    if args.dataset:
        datasets = [d for d in datasets if d.get("id") == args.dataset]
    if not datasets:
        print(tr("検査できる series の dataset が宣言にありません"), file=sys.stderr)
        return 3
    d = datasets[0]
    declare(d)
    snaps, low, high = plan_calls(len(nows), fixture, args.live_wait)
    print(tr("# dataset %s(期間の種類 %s)。今の数 %d。data.read を呼ぶのは、少なくとも %d 回、多くて %d 回ほど(上限 --max-calls %d、間隔 --interval %s 秒)") % (
        d["id"], DATASET["period_kind"], snaps, low, high, args.max_calls, args.interval))
    if args.dry_run:
        print(tr("--dry-run: 呼ばずに終わります"))
        return 0
    report = Report()
    try:
        run_checks(target, nows if fixture else [], args.live_wait, report)
    except Stop as stop:
        print(tr("止めました: %s") % tr(stop), file=sys.stderr)
        show_stderr_tail()
        return 3
    except ProviderError as error:
        print(tr("プロバイダーが断りました(%s)") % error.code, file=sys.stderr)
        return 3

    print(tr("\n# data.read を呼んだ回数: %d") % budget.calls)
    show_usability()
    show_name_note()
    passed_n, failed, untested = report.count("PASS"), report.count("FAIL"), report.count("UNTESTED")
    if failed:
        print(tr("結果: 失敗 %d 件(合格 %d・未検査 %d)。落ちた性質は上の「失敗」の行") % (failed, passed_n, untested))
        return 1
    if untested:
        print(tr("結果: 失敗なし。ただし未検査 %d 件(理由は上の「未検査」の行)。合格 %d 件だけでは「未来の情報を見ていない」とは言えません(失敗ではありません)") % (untested, passed_n))
        return 1 if args.strict else 2
    print(tr("結果: 全部合格(%d 件、未検査なし)。ここで見た性質の範囲です。先読みが無いことの証明ではありません") % passed_n)
    return 0


if __name__ == "__main__":
    sys.exit(main())
