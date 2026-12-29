#!/usr/bin/env python3
"""金融庁 EDINET の大量保有報告書(docTypeCode 350)・訂正(360)を、控えて(段0)索引にして(段1)渡すプロバイダー(読み取りだけ)。

段0 控え: 取得した書類一覧(日ごと)と、350・360 の書類(type=1 の ZIP)を、取得したそのままファイルで残す。
          置き場はこのファイルの隣の `raw/`(`<data root>/providers/edinet/raw/`)。書き換えない・消さない・足すだけ。
段1 索引: 一覧の欄だけから、会社×提出日の件数の系列 `filings_index.d1` を渡す。書類の中身(保有目的・保有割合)は
          まだ読まない(XBRL の欄名が未確認。実物を見てから別の dataset で足す)。

キー(Subscription-Key)は、EDINET の決まりで URL のクエリに入る。そのためこのプロバイダーは、キーも URL も
標準エラー・失敗の文・控えの索引・要求の記録のどこにも書かない(`scrub`・`Requests`、試験が確かめる)。

要求の間隔は 1 秒に 1 回以下。429・5xx は 2・4・8 秒で3回まで。規約: 短時間の大量アクセスの禁止(利用停止があり得る)。
試験のための入口(環境変数 EDINET_BASE_URL など)は、接続先が 127.0.0.1・localhost の時だけ効く(キーを別の所へ送らない)。
"""

import base64
import hashlib
import json
import os
import re
import shutil
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from datetime import date, datetime, timedelta, timezone

NAME = "edinet"
VERSION = "0.2.0"
PROTOCOL_MIN = (0, 1)
PROTOCOL_MAX = (0, 2)
STARTED_AT = datetime.now(timezone.utc)
INSTANCE = "i-" + uuid.uuid4().hex[:8]

DATASET = "filings_index.d1"
COVERAGE = "list_coverage.d1"
ARCHIVE = "archive_raw.d1"  # 段0 の控えだけ(行を返さない)。段1 の系列の続き・caught_up に触れない
BASE_URL = "https://api.edinet-fsa.go.jp"
DOC_TYPES = ("350", "360")  # 350 大量保有報告書(変更報告書を含む)、360 訂正大量保有報告書
JST = timezone(timedelta(hours=9))
LOOPBACK = ("127.0.0.1", "localhost")
DEFAULT_GAP_S = 1.0
RETRY_WAITS = (2.0, 4.0, 8.0)
# 1回の data.read の時間。本体は1回の呼びを 30 秒まで待つ(待ちが切れると接続が閉じ、控えの途中で止まる)ので、30 秒より十分短くする。
CALL_BUDGET_S = 15.0  # これを超えたら、次の書類(や次の日)を始めず、続きを cursor で返す(進んでいれば、日の途中でも)
CALL_HARD_S = 25.0  # どの要求・待ち・再試行も、呼びの始めからこの秒数の先へは伸びない(1件の応答が遅くても超えない)
MAX_DAYS_PER_CALL = 31
MIN_REQUEST_S = 2.0  # 新しい要求を始めるのに残っていなければならない時間(間隔の待ちを除く)
# 控えを回す時の守り(置き場の `raw/archive-limits.json` で、人が上げ下げする。壊れた値・範囲外の値は既定に戻す=厳しい側)
DEFAULT_MAX_REQUESTS_PER_DAY = 3000  # 日本時間の1日あたりの要求(再試行を含む)の上限
HARD_MAX_REQUESTS_PER_DAY = 20000
DEFAULT_MIN_FREE_GB = 20.0  # 置き場のディスクの空きがこれを切ったら止まる
FLOOR_MIN_FREE_GB = 5.0  # これより下げられない
COOLDOWN_S = 3600  # 429・5xx・つながらない、で止めた後に、控えを回すのを止めておく時間
AUTH_COOLDOWN_S = 12 * 3600  # 401 の後(キーを直すまで要求を繰り返さない)

HERE = os.path.dirname(os.path.abspath(__file__))


HISTORY_OVERRIDE = None  # 試験だけ(接続先が 127.0.0.1・localhost の時の EDINET_TEST_HISTORY_FROM。宣言の history_from を縮める)
NOW_OVERRIDE = None  # 試験だけ(接続先が 127.0.0.1・localhost の時の環境変数 EDINET_TEST_NOW)


def utcnow():
    return NOW_OVERRIDE if NOW_OVERRIDE is not None else datetime.now(timezone.utc)


def now():
    return utcnow().strftime("%Y-%m-%dT%H:%M:%SZ")


class Deadline(Exception):
    """この呼びの時間が尽きた(失敗ではない)。続きは cursor で返す。"""


class Refusal(Exception):
    def __init__(self, code, message, retryable=False, needs_human=False, detail=None):
        super().__init__(message)
        self.error = {"code": code, "message": message, "retryable": retryable, "needs_human": needs_human}
        if detail is not None:
            self.error["detail"] = detail


class Settings:
    """接続先・間隔・置き場。環境変数の入口は、接続先が 127.0.0.1・localhost の時だけ効く。"""

    def __init__(self):
        base = os.environ.get("EDINET_BASE_URL")
        self.base = BASE_URL
        self.gap_s = DEFAULT_GAP_S
        self.waits = RETRY_WAITS
        self.budget_s = CALL_BUDGET_S
        self.hard_s = CALL_HARD_S
        self.raw_dir = os.path.join(HERE, "raw")
        self.test_mode = False
        if base:
            host = urllib.parse.urlparse(base).hostname
            if host in LOOPBACK:
                self.test_mode = True
                self.base = base.rstrip("/")
                self.gap_s = float(os.environ.get("EDINET_TEST_GAP_S", "0"))
                self.waits = tuple(float(x) for x in os.environ.get("EDINET_TEST_WAITS", "0,0,0").split(","))
                self.budget_s = float(os.environ.get("EDINET_TEST_BUDGET_S", str(CALL_BUDGET_S)))
                self.hard_s = float(os.environ.get("EDINET_TEST_HARD_S", str(CALL_HARD_S)))
                if os.environ.get("EDINET_RAW_DIR"):
                    self.raw_dir = os.environ["EDINET_RAW_DIR"]
                if os.environ.get("EDINET_TEST_HISTORY_FROM"):
                    global HISTORY_OVERRIDE
                    HISTORY_OVERRIDE = os.environ["EDINET_TEST_HISTORY_FROM"]
                if os.environ.get("EDINET_TEST_NOW"):
                    global NOW_OVERRIDE
                    NOW_OVERRIDE = datetime.strptime(os.environ["EDINET_TEST_NOW"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
            # 127.0.0.1・localhost 以外は無視する(キーを送る先を環境変数で変えられない)。


LOG_PATH = None  # 標準エラーの行の写しを足す先(raw/provider.log)。本体は標準エラーの末尾20行しか持たず、止まった後には残らない
LOG_MOST = 1_000_000  # これを超えたら provider.log.1 に替える(古い1つだけ残す)
KNOWN_SECRET = None  # hello で受け取ったキー。どの行からも伏せる


def log(text, secret=None):
    """標準エラーに1行。同じ行を raw/provider.log にも足す(キーと URL は伏せた後の文だけ)。書けなくても止まらない。"""
    line = scrub(text, secret or KNOWN_SECRET)
    print(line, file=sys.stderr, flush=True)
    if LOG_PATH:
        try:
            if os.path.exists(LOG_PATH) and os.path.getsize(LOG_PATH) > LOG_MOST:
                os.replace(LOG_PATH, LOG_PATH + ".1")
            with open(LOG_PATH, "a", encoding="utf-8") as handle:
                handle.write("%s %s\n" % (now(), line))
        except OSError:
            pass


def scrub(text, secret=None):
    """キーと、キーを含む URL のクエリを、文から消す。"""
    text = str(text)
    if secret:
        text = text.replace(secret, "***")
    text = re.sub(r"(?i)subscription-key=[^&\s\"']*", "Subscription-Key=***", text)
    text = re.sub(r"https?://[^\s\"']+", "<url>", text)
    return text


# ---------------------------------------------------------------------------
# 段0: 控え(足すだけのファイル置き場)
# ---------------------------------------------------------------------------

class RawStore:
    def __init__(self, root, min_free_bytes=0):
        self.root = root
        self.min_free_bytes = min_free_bytes  # 書く前にこれだけの空きが残らなければ書かない(Refusal DISK_LOW)

    def _path(self, *parts):
        path = os.path.join(self.root, *parts)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        return path

    def put(self, rel, data):
        """既にあるファイルは書き換えない。書けたら True、既にあれば False。"""
        path = self._path(*rel)
        if os.path.exists(path):
            return False
        self.check_space(len(data))
        tmp = path + ".part"
        with open(tmp, "wb") as handle:
            handle.write(data)
        os.replace(tmp, path)
        return True

    def check_space(self, need=0):
        if self.min_free_bytes and shutil.disk_usage(self.root).free - need < self.min_free_bytes:
            raise Refusal("DISK_LOW", "控えの置き場の空きが下限(%.0f GB)を切るので止めました。空きを作るか、raw/archive-limits.json の min_free_gb を見直してください"
                          % (self.min_free_bytes / 1e9), needs_human=True)

    def has(self, *rel):
        return os.path.exists(os.path.join(self.root, *rel))

    def records(self, name):
        """索引・記録の行。止めた時に切れた行は読み飛ばす(次の書き込みが行を改めるので、切れた行は途中にも残りうる)。書類そのものは docs/ にあり、索引の行は読み直しで補われる。"""
        path = os.path.join(self.root, name)
        if not os.path.exists(path):
            return []
        with open(path, encoding="utf-8") as handle:
            lines = [line for line in handle.read().split("\n") if line.strip()]
        rows = []
        for line in lines:
            try:
                row = json.loads(line)
            except ValueError:
                continue
            if isinstance(row, dict):
                rows.append(row)
        return rows

    def record(self, name, row):
        """索引・要求の記録に1行足す(キー・URL・クエリは入れない)。前の書き込みが途中で切れていたら、行を改めてから足す。"""
        path = self._path(name)
        glue = ""
        if os.path.exists(path) and os.path.getsize(path) > 0:
            with open(path, "rb") as handle:
                handle.seek(-1, os.SEEK_END)
                if handle.read(1) != b"\n":
                    glue = "\n"
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(glue + json.dumps(row, ensure_ascii=False, sort_keys=True) + "\n")

    def read_json(self, name):
        try:
            with open(os.path.join(self.root, name), encoding="utf-8") as handle:
                value = json.load(handle)
            return value if isinstance(value, dict) else {}
        except (OSError, ValueError):
            return {}

    def write_json(self, name, value):
        """作り直す小さな状態のファイル(控えの書類ではない)。一時のファイルに書いて置き換える。"""
        path = self._path(name)
        tmp = path + ".part"
        with open(tmp, "w", encoding="utf-8") as handle:
            json.dump(value, handle, ensure_ascii=False, sort_keys=True)
        os.replace(tmp, path)

    def count_requests(self, jst_day):
        """要求の記録(attempts.jsonl)のうち、日本時間の日 jst_day のもの(再試行を含む)の数。"""
        n = 0
        for row in self.records("attempts.jsonl"):
            try:
                stamp = datetime.strptime(row["at"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
            except (KeyError, ValueError, TypeError):
                continue
            if stamp.astimezone(JST).strftime("%Y-%m-%d") == jst_day:
                n += 1
        return n

    def last_request_at(self):
        """最後に EDINET へ要求を送った時刻(time.time())。無い・読めない時は 0。"""
        value = self.read_json("last-request.json").get("at")
        return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else 0.0

    def note_request_at(self, at):
        self.write_json("last-request.json", {"at": at})

    def clean_partial(self):
        """止められた時に残った書きかけ(`.part`)を消す。完成した書類は名前を替えてから置かれるので、書きかけは書類ではない。"""
        for sub in ("docs", "lists", ""):
            folder = os.path.join(self.root, sub)
            if not os.path.isdir(folder):
                continue
            for name in os.listdir(folder):
                if name.endswith(".part"):
                    try:
                        os.remove(os.path.join(folder, name))
                    except OSError:
                        pass


class RawLock:
    """控えの置き場を書くのは同時に1つだけ(`raw/.lock`)。取れなければ Refusal BUSY。プロセスが終われば OS が離す。"""

    def __init__(self, root):
        self.path = os.path.join(root, ".lock")
        self.handle = None

    def __enter__(self):
        os.makedirs(os.path.dirname(self.path), exist_ok=True)
        self.handle = open(self.path, "a+b")
        try:
            try:
                import fcntl
                fcntl.flock(self.handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except ImportError:
                import msvcrt
                self.handle.seek(0)
                msvcrt.locking(self.handle.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError:
            self.handle.close()
            self.handle = None
            raise Refusal("BUSY", "別の取り込みが控えの置き場を書いています。終わってからやり直してください", retryable=True)
        return self

    def __exit__(self, *exc):
        if self.handle is not None:
            self.handle.close()  # 閉じれば離れる
            self.handle = None


def read_limits(store, test_mode):
    """`raw/archive-limits.json` の {max_requests_per_day, min_free_gb}。無い・壊れている・範囲外は、既定(厳しい側)。"""
    cap, free = DEFAULT_MAX_REQUESTS_PER_DAY, (0.0 if test_mode else DEFAULT_MIN_FREE_GB)
    data = store.read_json("archive-limits.json")
    n = data.get("max_requests_per_day")
    if isinstance(n, int) and not isinstance(n, bool) and 1 <= n <= HARD_MAX_REQUESTS_PER_DAY:
        cap = n
    g = data.get("min_free_gb")
    if isinstance(g, (int, float)) and not isinstance(g, bool) and g >= (0 if test_mode else FLOOR_MIN_FREE_GB):
        free = float(g)
    return cap, free


# ---------------------------------------------------------------------------
# EDINET への要求(キーは URL のクエリ。URL は外に出さない)
# ---------------------------------------------------------------------------

class Client:
    def __init__(self, settings, key, store, cap=None, used=0):
        self.settings, self.key, self.store = settings, key, store
        self.last = 0.0  # この Client が最後に要求を送った時刻(time.time())
        self.cap, self.used = cap, used  # その日(日本時間)の要求の上限と、ここまでの数(再試行を含む)
        self.deadline = None  # time.monotonic() の時刻。呼びの始めからの hard_s の先(None なら制限なし)

    def left(self):
        """この呼びの終わりまでの残り秒(制限なしなら None)。"""
        return None if self.deadline is None else self.deadline - time.monotonic()

    def _wait_gap(self):
        """前の要求から gap_s 以上あけて送る。前の要求の時刻は `raw/last-request.json` にも残す
        (1回の取り込みの中だけでなく、取り込みをまたいでも・別のプロセスでも守る。raw/.lock を持っている間だけ書き換わる)。
        時計が戻っていても(残った時刻が未来)、待つのは gap_s まで。"""
        gap = self.settings.gap_s
        last = max(self.last, self.store.last_request_at())
        wait = min(last + gap - time.time(), gap)
        if wait > 0:
            time.sleep(wait)
        self.last = time.time()
        self.store.note_request_at(self.last)

    def get(self, path, query):
        """GET して (状態コード, 本文のバイト列, JSON なら中身) を返す。失敗は Refusal(文にキーも URL も入れない)。"""
        url = "%s%s?%s" % (self.settings.base, path,
                            urllib.parse.urlencode(dict(query, **{"Subscription-Key": self.key})))
        attempt = 0
        while True:
            if self.cap is not None and self.used >= self.cap:
                raise Refusal("ARCHIVE_LIMIT", "きょう(日本時間)の要求の上限(%d)に達しました。続きは日が変わってから(上限は raw/archive-limits.json で人が変えます)" % self.cap)
            left = self.left()
            if attempt == 0 and left is not None and left < self.settings.gap_s + MIN_REQUEST_S:
                raise Deadline()  # 新しい要求を始める時間が残っていない(失敗の後の再試行では、ここへ来ない)
            self.used += 1
            self._wait_gap()
            left = self.left()
            status, body, why = self._once(url, None if left is None else max(1.0, min(30.0, left)))
            self.store.record("attempts.jsonl", {"at": now(), "path": path, "attempt": attempt, "status": status, "why": why})
            if status == 200:
                return body
            if status == 401 or status == 403:
                raise Refusal("AUTH_REQUIRED", "EDINET のキーが受け付けられませんでした(401)。画面のプロバイダー設定で確かめてください",
                              needs_human=True)
            if status == 404:
                raise Refusal("NOT_FOUND", "その書類はありません(閲覧期間を過ぎた可能性があります)", detail={"status": 404})
            if status in (429, 500, 502, 503, 504, 0) and attempt < len(self.settings.waits):
                wait, left = self.settings.waits[attempt], self.left()
                # 待って再試行する時間が残っていなければ、再試行を尽くした時と同じに失敗として返す(止めて冷やす)。
                # 時間切れの印で返すと、失敗が続く相手に呼びごとに要求を重ねてしまう。
                if left is None or left >= wait + self.settings.gap_s + MIN_REQUEST_S:
                    time.sleep(wait)
                    attempt += 1
                    continue
            if status == 429:
                raise Refusal("RATE_LIMITED", "EDINET が要求の多さを理由に断りました(429)。間隔を空けて再試行してください",
                              retryable=True)
            if status == 0:
                raise Refusal("CONNECT", "EDINET につながりません", retryable=True)
            raise Refusal("UPSTREAM", "EDINET が失敗を返しました(%d)" % status, retryable=status >= 500,
                          detail={"status": status})

    def _once(self, url, timeout=30.0):
        """1回の要求。(状態コード, 本文, 理由の短い名前)。EDINET は失敗でも HTTP 200 で本文の status に入れることがある。
        timeout は1回の読み書きの待ち。ゆっくり少しずつ送ってくる相手でも、呼びの終わり(deadline)を超えて読み続けない。"""
        request = urllib.request.Request(url, headers={"User-Agent": "quantsdig-edinet"})
        try:
            with urllib.request.urlopen(request, timeout=timeout) as reply:
                chunks = []
                while True:
                    chunk = reply.read(65536)
                    if not chunk:
                        break
                    chunks.append(chunk)
                    if self.deadline is not None and time.monotonic() > self.deadline:
                        raise TimeoutError("deadline")
                body = b"".join(chunks)
                kind = reply.headers.get("Content-Type", "")
        except urllib.error.HTTPError as error:
            return error.code, b"", "http"
        except (urllib.error.URLError, TimeoutError, ConnectionError, OSError):
            return 0, b"", "connect"
        if "json" in kind:
            try:
                data = json.loads(body.decode("utf-8"))
            except ValueError:
                return 502, b"", "bad_json"
            inner = None
            if isinstance(data, dict):
                inner = data.get("statusCode")
                if inner is None and isinstance(data.get("metadata"), dict):
                    inner = data["metadata"].get("status")
            try:
                inner = int(inner) if inner is not None else 200
            except (TypeError, ValueError):
                inner = 502
            if inner != 200:
                return inner, b"", "json_status"
        return 200, body, "ok"


# ---------------------------------------------------------------------------
# 段1: 一覧から会社×提出日の件数の行を作る
# ---------------------------------------------------------------------------

def submit_instant(text):
    """`YYYY-MM-DD hh:mm`(日本時間)→ UTC の時刻。読めなければ None。"""
    if not isinstance(text, str) or not re.match(r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}(:\d{2})?$", text):
        return None
    fmt = "%Y-%m-%d %H:%M:%S" if text.count(":") == 2 else "%Y-%m-%d %H:%M"
    return datetime.strptime(text, fmt).replace(tzinfo=JST).astimezone(timezone.utc)


RETENTION_YEARS = 5  # 縦覧は受理から5年(財務局の説明。訂正は元の書類と同じ=親の受理日から、と読む)


def add_years(day, years):
    """day の years 年後。2月29日の5年後が無ければ2月28日(早い方=取り逃しを避ける側)。"""
    try:
        return day.replace(year=day.year + years)
    except ValueError:
        return day.replace(year=day.year + years, day=28)


def submit_day(text):
    at = submit_instant(text)
    return at.astimezone(JST).date() if at is not None else None


def expiry_of(item, parent_days):
    """(取れなくなる日の見込み, 根拠)。財務局の休日で延びる分(翌営業日)は数えない=早めに見積もる。
    350: 自分の提出日+5年。360: 親の提出日+5年(親が分からなければ None と "parent_unknown" = いちばん急ぐ側で扱う)。"""
    day = submit_day(item.get("submitDateTime"))
    if str(item.get("docTypeCode")) == "360":
        parent = parent_days.get(str(item.get("parentDocID") or ""))
        if parent is None:
            return None, "parent_unknown"
        return add_years(parent, RETENTION_YEARS).strftime("%Y-%m-%d"), "parent"
    if day is None:
        return None, "own_unreadable"
    return add_years(day, RETENTION_YEARS).strftime("%Y-%m-%d"), "own"


def order_by_expiry(items, parent_days):
    """取る順番: 取れなくなる日が近い順。親が分からないものは先頭(見積もれないので、急ぐ側に倒す)。"""
    def key(item):
        expires, basis = expiry_of(item, parent_days)
        return (expires is not None, expires or "", str(item.get("docID")))
    return sorted(items, key=key)


CHANGE_DAY = date(2026, 5, 1)  # 保有割合の計算・共同保有者の範囲の改正の施行日(新旧の様式は報告義務の発生日で分かれる。提出日ではない)


def rows_from_list(day, results, observed=None, unreadable=0):
    """日 day の一覧の `results` から、(行の配列, 対象に数えなかった件数)。会社 = 対象会社の EDINET コード。
    取下げられた印(withdrawalStatus が 2)は系列に入れない: 取得した時点の状態で、その日に知られていたことではないため。
    observed: docID → "live"(提出された日のうちに一覧で見た)/"backfilled"(後から取った)。
    unreadable: その日の一覧で中身が空になっていた行の数(期限切れ・取下げ)。会社が分からないので行にはできない=
    「その日、その会社は無かった」の証拠にならないことを、全部の行に印として付ける。"""
    observed = observed or {}
    groups, skipped = {}, 0
    for item in results:
        if not isinstance(item, dict) or str(item.get("docTypeCode")) not in DOC_TYPES:
            continue
        entity = item.get("subjectEdinetCode") or item.get("issuerEdinetCode")
        at = submit_instant(item.get("submitDateTime"))
        if not entity or at is None or at.astimezone(JST).strftime("%Y-%m-%d") != day:
            skipped += 1
            continue
        group = groups.setdefault(entity, {"n_reports": 0, "n_corrections": 0, "n_withdrawal_notices": 0,
                                           "n_observed_live": 0, "n_backfilled": 0, "latest": at})
        if str(item.get("docTypeCode")) == "360":
            group["n_corrections"] += 1
        else:
            group["n_reports"] += 1
        if str(item.get("withdrawalStatus")) == "1":
            group["n_withdrawal_notices"] += 1
        group["n_observed_live" if observed.get(str(item.get("docID"))) == "live" else "n_backfilled"] += 1
        group["latest"] = max(group["latest"], at)
    rows = []
    for entity in sorted(groups):
        group = groups[entity]
        fields = {k: str(group[k]) for k in ("n_reports", "n_corrections", "n_withdrawal_notices",
                                             "n_observed_live", "n_backfilled")}
        fields["n_unreadable_in_day"] = str(unreadable)
        row = {"entity": entity, "period": day, "fields": fields, "source_ref": "edinet:list:" + day}
        # 公表時刻 published_at は、全部の書類を当日のうちに見た行にだけ付ける。後から取った書類を含む行に付けると、
        # 過去分の取り込みで「その時刻から読める」ことになり、当時見えなかった物(後で取下げ・期限切れで消える物を除いた数)が過去に見える。
        # 付けない行は、過去分では読まれず、ふだんの取り込みでは取得した時刻から読める(data.md 4.23)。
        if group["n_backfilled"] == 0:
            row["published_at"] = group["latest"].strftime("%Y-%m-%dT%H:%M:%SZ")
        rows.append(row)
    return rows, skipped


def coverage_row(day, results, seen_at):
    """日 day の一覧の取れ具合(会社の行とは別に、独立に参照できる)。会社の行が0でも、
    「一覧が空だった日(n_items=0)」と「全部の行が期限切れ・取下げで中身が空だった日(n_unreadable=n_items)」を分ける。
    取得した時点の事実(その時刻に、その日の一覧がこう見えた)なので、公表時刻 published_at は一覧を取った時刻 seen_at にする。
    その日の出来事を公表した時刻ではない。付けないと、過去分の取り込みで読まれず(data.md 4.23)、取れなかった日の印がちょうど要る過去の日に見えなくなる。"""
    items = [i for i in results if isinstance(i, dict)]
    targets = [i for i in items if str(i.get("docTypeCode")) in DOC_TYPES]
    unreadable = [i for i in items if i.get("docTypeCode") is None]
    return {"entity": "*", "period": day, "published_at": seen_at, "source_ref": "edinet:list:" + day,
            "fields": {"n_items": str(len(items)), "n_targets": str(len(targets)), "n_unreadable": str(len(unreadable))}}


def reason_of(refusal):
    """取れなかった理由(コードだけ)。文・URL は入れない。"""
    code, detail = refusal.error["code"], refusal.error.get("detail") or {}
    if code == "NOT_FOUND":
        return "404"
    if code == "RATE_LIMITED":
        return "429"
    if code == "AUTH_REQUIRED":
        return "401"
    if code == "UPSTREAM":
        return "http_%s" % detail.get("status", "unknown")
    return code.lower()


def today_jst():
    return utcnow().astimezone(JST).date()


def history_from():
    if HISTORY_OVERRIDE is not None:
        return HISTORY_OVERRIDE
    today = today_jst()
    return (today.replace(year=today.year - 10) + timedelta(days=1)).strftime("%Y-%m-%d")


def parse_day(text, name):
    try:
        return datetime.strptime(text, "%Y-%m-%d").date()
    except (ValueError, TypeError):
        raise Refusal("INVALID_PARAMS", "%s は YYYY-MM-DD です" % name)


class Provider:
    def __init__(self):
        self.greeted = False
        self.secrets = {}
        self.settings = Settings()
        self.store = RawStore(self.settings.raw_dir)
        self.cap = None
        self.soft_at, self.progress, self.last_requests = float("inf"), 0, 0
        global LOG_PATH
        try:
            os.makedirs(self.settings.raw_dir, exist_ok=True)
            LOG_PATH = os.path.join(self.settings.raw_dir, "provider.log")
        except OSError:
            LOG_PATH = None

    def hello(self, params):
        try:
            wanted = params["protocol"]
            low = tuple(int(x) for x in wanted["min"].split("."))
            high = tuple(int(x) for x in wanted["max"].split("."))
        except (KeyError, ValueError, AttributeError, TypeError):
            raise Refusal("INVALID_PARAMS", "hello.params.protocol は {min, max} です")
        best = min(high, PROTOCOL_MAX)
        if best < max(low, PROTOCOL_MIN) or best[0] != PROTOCOL_MAX[0]:
            raise Refusal("PROTOCOL_MISMATCH", "話せる版が重なりません",
                          detail={"provider": {"min": "%d.%d" % PROTOCOL_MIN, "max": "%d.%d" % PROTOCOL_MAX}})
        self.secrets = params.get("secrets") or {}
        global KNOWN_SECRET
        KNOWN_SECRET = self.secrets.get("subscription_key") or None
        self.greeted = True
        return {"protocol": "%d.%d" % best, "provider": {"name": NAME, "version": VERSION}, "epoch": "e-" + INSTANCE,
                "instance": {"id": INSTANCE, "started_at": STARTED_AT.strftime("%Y-%m-%dT%H:%M:%SZ")}, "now": now()}

    def key(self):
        key = self.secrets.get("subscription_key")
        if not key:
            raise Refusal("AUTH_REQUIRED", "EDINET の Subscription-Key が未設定です。画面の「データ設定」→「プロバイダー」→ edinet で入れてください",
                          needs_human=True)
        return key

    def read_data(self, params):
        dataset = params.get("dataset")
        if dataset not in (DATASET, COVERAGE, ARCHIVE):
            raise Refusal("NOT_SUPPORTED", "宣言していない dataset です")
        # 控えの置き場を書くのは同時に1つだけ。書きかけが残っていれば消してから始める。
        began = time.monotonic()
        log("data.read %s period_from=%s period_to=%s cursor=%s" % (
            dataset, params.get("period_from"), params.get("period_to"), self.cursor_text(params.get("cursor"))))
        try:
            with RawLock(self.settings.raw_dir):
                result = self.read_locked(dataset, params)
        except Refusal as refusal:
            log("data.read 失敗 %s(%.1f 秒)" % (refusal.error.get("code"), time.monotonic() - began))
            raise
        log("data.read 返す: 行 %d 件・complete=%s・次=%s(%.1f 秒・要求 %s 回)" % (
            len(result["rows"]), result["complete"], self.cursor_text(result["next_cursor"]), time.monotonic() - began,
            self.last_requests))
        return result

    @staticmethod
    def cursor_text(cursor):
        """cursor を読める形に(日付と件数だけ。読めなければ印だけ)。"""
        if cursor is None:
            return None
        try:
            return base64.b64decode(cursor, validate=True).decode()
        except (ValueError, UnicodeDecodeError):
            return "(読めない)"

    def read_locked(self, dataset, params):
        archive = dataset == ARCHIVE
        self.store.clean_partial()
        self.cap, free_gb = read_limits(self.store, self.settings.test_mode)
        self.store.min_free_bytes = int(free_gb * 1e9)
        if archive:
            self.check_cooldown()
        start = None
        if params.get("cursor") is not None:
            try:
                # 「YYYY-MM-DD」=その日まで済み(続きは翌日から)。「YYYY-MM-DD+n」=その日は途中(n 件まで控えた)で、同じ日から続ける。
                text = base64.b64decode(params["cursor"], validate=True).decode()
                day_text, plus, count = text.partition("+")
                if plus and not count.isdigit():
                    raise ValueError("cursor")
                start = parse_day(day_text, "cursor") + (timedelta(0) if plus else timedelta(days=1))
            except (ValueError, Refusal):
                raise Refusal("INVALID_PARAMS", "cursor は前の答えの next_cursor です")
        first = parse_day(params["period_from"], "period_from") if params.get("period_from") else None
        if first is not None:
            start = first if start is None else max(start, first)
        if start is None:
            start = parse_day(history_from(), "history_from")
        end = today_jst()
        if params.get("period_to"):
            end = min(end, parse_day(params["period_to"], "period_to") - timedelta(days=1))
        entities = params.get("entities")
        if entities is not None and not (isinstance(entities, list) and all(isinstance(e, str) for e in entities)):
            raise Refusal("INVALID_PARAMS", "entities は文字列の配列です")
        key = self.key()
        self.load_index()
        used = self.store.count_requests(today_jst().strftime("%Y-%m-%d"))
        client = Client(self.settings, key, self.store, cap=self.cap, used=used)
        started = time.monotonic()
        client.deadline = started + self.settings.hard_s
        self.soft_at = started + self.settings.budget_s
        self.progress = 0  # この呼びで進んだ数(控えた書類・済んだ日)。0 のまま時間が尽きたら、止める(同じ所を呼びごとに叩かない)
        rows, last_done, day, paused = [], None, start, None
        self.last_requests = 0
        try:
            while day <= end and (day - start).days < MAX_DAYS_PER_CALL:
                if last_done is not None and time.monotonic() - started > self.settings.budget_s:
                    break
                try:
                    company_rows, coverage = self.archive_day(client, day.strftime("%Y-%m-%d"))
                except Deadline:
                    if self.progress == 0:
                        raise Refusal("CONNECT", "EDINET の応答が遅く、1回の呼びの時間のうちに1件も進めませんでした", retryable=True)
                    paused = day  # その日は済みにしない。ここまでに控えた書類は、続きの回で取り直さない
                    break
                if not archive:  # 控えだけの dataset は、行を返さない(Data Plane に何も出さない)
                    rows.extend(company_rows if dataset == DATASET else [coverage])
                self.progress += 1
                last_done, day = day, day + timedelta(days=1)
        except Refusal as refusal:
            if archive:
                resume = (last_done + timedelta(days=1)) if last_done is not None else start
                self.note_stop(refusal, last_done, client.used)
                refusal.error["message"] += "(控えは %s の前まで済んでいます。続きは period_from=%s から)" % (resume.strftime("%Y-%m-%d"), resume.strftime("%Y-%m-%d"))
            raise
        except Exception as error:  # 中の誤り: 型の名前だけ(キー・URL を含み得る文を出さない)
            log("内部の誤り: %s" % type(error).__name__, key)
            raise Refusal("INTERNAL", "内部の誤りです")
        if entities is not None:
            rows = [r for r in rows if r["entity"] in entities]
        self.last_requests = client.used - used
        reached = last_done if last_done is not None else start - timedelta(days=1)
        partial = None
        if paused is not None:
            day_text = paused.strftime("%Y-%m-%d")
            partial = {"day": day_text, "docs": self.docs_done(day_text)}
        if archive:
            self.store.write_json("archive-state.json", {"stop": None, "reached": reached.strftime("%Y-%m-%d"), "updated": now(),
                                                         "requests_today": client.used, "partial": partial})
        # 今日の一覧は1日の中で増え続け(昼の更新が続く)、過去の日の一覧は日付が変わった後に確定する。今日の分まで読んでも、
        # 続きは「昨日」から(今日と昨日を次の回でもう一度読む)。今日を終わった日にすると、取った後に出た提出を二度と見ない。
        cursor_day = min(reached, today_jst() - timedelta(days=1))
        cursor_text = cursor_day.strftime("%Y-%m-%d")
        if partial is not None:
            # 日の途中で時間が尽きた: その日から続ける。件数を入れるのは、呼びごとに cursor が必ず進むようにするため
            # (本体は「行なし・未完了・cursor が動かない」答えを誤りとして止める)。
            cursor_text = "%s+%d" % (partial["day"], partial["docs"])
        return {"rows": rows, "next_cursor": base64.b64encode(cursor_text.encode()).decode(),
                "complete": paused is None and reached >= end}

    def check_cooldown(self):
        """429・5xx・401 などで止めた後は、決めた時間のあいだ控えを回さない(繰り返し叩かない)。"""
        stop = self.store.read_json("archive-state.json").get("stop")
        if not isinstance(stop, dict):
            return
        try:
            until = datetime.strptime(stop["until"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
        except (KeyError, ValueError, TypeError):
            return
        if utcnow() < until:
            raise Refusal("ARCHIVE_COOLDOWN", "控えを回すのを %s まで止めています(止めた理由: %s)。時間が過ぎれば同じ命令で続きから進みます"
                          % (stop["until"], stop.get("code")), needs_human=stop.get("code") == "AUTH_REQUIRED")

    def note_stop(self, refusal, last_done, used):
        """控えを回していて止まった理由を残す(キー・URL を含まない短い文だけ)。"""
        code = refusal.error["code"]
        wait = {"RATE_LIMITED": COOLDOWN_S, "UPSTREAM": COOLDOWN_S, "CONNECT": COOLDOWN_S, "AUTH_REQUIRED": AUTH_COOLDOWN_S}.get(code)
        state = self.store.read_json("archive-state.json")
        state.update({"updated": now(), "requests_today": used,
                      "stop": {"code": code, "at": now(),
                               "until": (utcnow() + timedelta(seconds=wait)).strftime("%Y-%m-%dT%H:%M:%SZ") if wait else None}})
        if last_done is not None:
            state["reached"] = last_done.strftime("%Y-%m-%d")
        self.store.write_json("archive-state.json", state)

    def docs_done(self, day):
        """日 day の一覧で見つけた書類のうち、控えた物(と、なかった物)の数。途中の日の cursor に入れる。"""
        return sum(1 for doc_id, record in self.seen.items()
                   if record.get("date") == day and (self.store.has("docs", doc_id + ".type1.zip") or doc_id in self.missing))

    def load_index(self):
        """控えの索引を読み戻す(前の呼び出し・前の起動の分も含めて、同じ書類を二重に数えない)。"""
        self.seen, self.missing, self.changes = {}, set(), set()
        for record in self.store.records("index.jsonl"):
            kind = record.get("kind")
            if kind == "seen":
                self.seen[record["docID"]] = record
            elif kind == "doc_missing":
                self.missing.add(record["docID"])
            elif kind in ("state_change", "unseen_unreadable"):
                self.changes.add((record["docID"], record.get("state")))
        # 書類は置かれたのに、索引の行を書く前に止められた物には、見つけた印つきで行を足す(取得した時刻は分からないのでファイルの時刻)。
        documented = {r["docID"] for r in self.store.records("index.jsonl") if r.get("kind") == "doc"}
        folder = os.path.join(self.store.root, "docs")
        for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
            if not name.endswith(".type1.zip") or name[:-len(".type1.zip")] in documented:
                continue
            path = os.path.join(folder, name)
            with open(path, "rb") as handle:
                data = handle.read()
            stamp = datetime.fromtimestamp(os.path.getmtime(path), timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
            self.store.record("index.jsonl", {"kind": "doc", "docID": name[:-len(".type1.zip")], "type": 1, "fetched_at": stamp,
                                              "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data), "recovered": True})

    def archive_day(self, client, day):
        """日 day の一覧と 350・360 の書類を控え、その日の行を返す。控えたファイルは書き換えない。
        段0 に必ず残すもの: 取得した時刻(fetched_at)・取れなかった理由(コードだけ)・初めて見た時が当日かどうか(observed)。"""
        self.store.check_space()  # 空きの下限を切っていれば、要求する前に止まる
        body = client.get("/api/v2/documents.json", {"date": day, "type": 2})
        list_seen_at = now()
        digest = hashlib.sha256(body).hexdigest()
        try:
            results = json.loads(body.decode("utf-8")).get("results") or []
        except (ValueError, AttributeError):
            raise Refusal("UPSTREAM", "EDINET の一覧を読めませんでした")
        items = [i for i in results if isinstance(i, dict)]
        targets = [i for i in items if str(i.get("docTypeCode")) in DOC_TYPES]
        empties = [i for i in items if i.get("docTypeCode") is None]  # 期限切れ・取下げで中身が空になった行
        if self.store.put(("lists", "%s.%s.json" % (day, digest[:12])), body):
            self.store.record("index.jsonl", {"kind": "list", "date": day, "fetched_at": now(), "sha256": digest,
                                              "bytes": len(body), "n_items": len(items), "n_targets": len(targets),
                                              "n_unreadable": len(empties)})
        # 空になった行: 前に見た書類なら「状態が変わった」と記録する。控えは消さない。「当時は無かった」とはしない。
        for item in empties:
            doc_id = str(item.get("docID") or "")
            if not doc_id:
                continue
            state = "withdrawn" if str(item.get("withdrawalStatus")) in ("1", "2") else "unreadable_expired_or_unknown"
            if (doc_id, state) in self.changes:
                continue
            self.changes.add((doc_id, state))
            known = doc_id in self.seen
            self.store.record("index.jsonl", {"kind": "state_change" if known else "unseen_unreadable", "docID": doc_id,
                                              "state": state, "date": day, "fetched_at": now()})
        parent_days = {k: submit_day(v.get("submit_at")) for k, v in self.seen.items() if v.get("submit_at")}
        for item in targets:
            parent_days.setdefault(str(item.get("docID")), submit_day(item.get("submitDateTime")))
        today = today_jst().strftime("%Y-%m-%d")
        for item in order_by_expiry(targets, parent_days):
            doc_id = str(item.get("docID") or "")
            if not re.match(r"^[A-Za-z0-9]{8}$", doc_id):
                continue
            if doc_id not in self.seen:
                expires, basis = expiry_of(item, parent_days)
                submitted = submit_day(item.get("submitDateTime"))
                record = {"kind": "seen", "docID": doc_id, "date": day, "fetched_at": now(),
                          "submit_at": item.get("submitDateTime"), "doc_type": str(item.get("docTypeCode")),
                          "parent_doc_id": item.get("parentDocID"), "form_code": item.get("formCode"),
                          "ordinance_code": item.get("ordinanceCode"),
                          # 当日のうちに一覧で見たら live、後から取ったら backfilled(後から取ったものは「当時見た」ではない)
                          "observed": "live" if submitted is not None and submitted.strftime("%Y-%m-%d") == today else "backfilled",
                          "expires_on": expires, "expires_basis": basis,
                          # 2026-05-01 の改正の新旧の様式は、報告義務の発生日(本文にある)で分かれる。提出日では決めない。
                          "era": "unresolved", "submitted_on_or_after_change": bool(submitted is not None and submitted >= CHANGE_DAY),
                          "obligation_date": None}
                self.store.record("index.jsonl", record)
                self.seen[doc_id] = record
            if self.store.has("docs", doc_id + ".type1.zip") or doc_id in self.missing:
                continue
            if self.progress > 0 and time.monotonic() > self.soft_at:
                raise Deadline()  # 日の途中でも、書類と書類の間で返す(1件目は必ず取る=呼びごとに進む)
            try:
                data = client.get("/api/v2/documents/" + doc_id, {"type": 1})
            except Refusal as refusal:
                reason = reason_of(refusal)
                self.store.record("index.jsonl", {"kind": "doc_missing" if reason == "404" else "doc_failed", "docID": doc_id,
                                                  "date": day, "fetched_at": now(), "reason": reason})
                if reason != "404":
                    raise
                self.missing.add(doc_id)
                self.progress += 1
                continue
            self.store.put(("docs", doc_id + ".type1.zip"), data)
            self.progress += 1
            self.store.record("index.jsonl", {"kind": "doc", "docID": doc_id, "type": 1, "date": day, "fetched_at": now(),
                                              "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)})
        observed = {k: v["observed"] for k, v in self.seen.items()}
        rows, skipped = rows_from_list(day, results, observed, len(empties))
        if skipped:
            log("%s: 会社や提出日時が読めない %d 件は行にしませんでした(控えには残っています)" % (day, skipped))
        return rows, coverage_row(day, results, list_seen_at)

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
        if method == "data.read":
            return self.read_data(params or {})
        if method in ("subscribe", "unsubscribe"):
            topics = (params or {}).get("topics") or []
            return {"granted": [], "denied": [{"topic": t.get("topic"), "reason": "NOT_SUPPORTED"} for t in topics]}
        if method in ("orders.place", "orders.cancel", "orders.amend"):
            raise Refusal("READ_ONLY_STAGE", "このプロバイダーは読み取りだけです")
        raise Refusal("METHOD_NOT_FOUND", "知らないメソッドです: %s" % method)


def spec():
    ints = [{"name": n, "type": "integer", "unit": "count", "description": d} for n, d in (
        ("n_reports", "その会社を対象に、その日に提出された大量保有報告書・変更報告書(docTypeCode 350)の数"),
        ("n_corrections", "同じく訂正報告書(docTypeCode 360)の数"),
        ("n_withdrawal_notices", "同じく、取下書(withdrawalStatus が 1)の数"),
        ("n_observed_live", "うち、提出された日のうちに一覧で初めて見た書類の数(当時に実際に見た)"),
        ("n_backfilled", "うち、後から取って初めて見た書類の数(当時に見たのではない=後から取って推定)"),
        ("n_unreadable_in_day", "その日の一覧で中身が空になっていた行の数(期限切れ・取下げ)。会社が分からず行にできないので、その日の全部の行に付く。0 でない日の「行が無い」は「当時は無かった」の証拠にならない"))]
    return {
        "provider": {"name": NAME, "version": VERSION},
        "protocol": {"min": "%d.%d" % PROTOCOL_MIN, "max": "%d.%d" % PROTOCOL_MAX},
        "kind": "external", "execution": "API", "connection": {"always_on": False}, "limits": {"session_idle_s": 600},
        "features": {},
        "markets": {}, "rules": {"ruleset": "RATE"},
        "data": {"datasets": [{
            "id": DATASET, "shape": "series", "schema_version": 1,
            "title": "EDINET 大量保有報告書の提出の索引(会社×提出日)",
            "description": "対象会社(EDINET コード)ごと・提出日ごとの、大量保有・変更・訂正・取下書の件数。一覧の欄だけから作り、書類の中身は読まない。書類は控えとして残す",
            "entity": {"kind": "custom"},
            "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
            "fields": ints,
            "publication": {"stamped": True, "availability": "next_day"},
            "storage": {"sealed": False}, "schedule": {"daily": True},
            "history_from": history_from(), "access": "GRANTED", "rate_limit": "1/s",
            "terms": {"storable": "CONDITIONAL", "conditions": "出典(EDINET閲覧(提出)サイト、公共データ利用規約 PDL1.0)と、加工した事実・主体を書くこと"},
        }, {
            "id": COVERAGE, "shape": "series", "schema_version": 1,
            "title": "EDINET 書類一覧の取れ具合(日ごと)",
            "description": "日ごとの一覧の件数と、中身が空だった行(期限切れ・取下げ)の数。会社の行が0の日が「対象なし」か「取れなかった」かを分けるための、独立した系列。取得した時点の事実で、公表時刻 published_at は一覧を取った時刻(その日の出来事を公表した時刻ではない)",
            "entity": {"kind": "market"},
            "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
            "fields": [{"name": n, "type": "integer", "unit": "count", "description": d} for n, d in (
                ("n_items", "その日の一覧の行の数(全種別)"),
                ("n_targets", "うち docTypeCode が 350・360 の行の数"),
                ("n_unreadable", "うち中身が空になっていた行の数(期限切れ・取下げ)。n_items が 0 でなく n_targets が 0 で n_unreadable が n_items と等しい日は「取れなかった日」"))],
            "publication": {"stamped": True, "availability": "next_day"},
            "storage": {"sealed": False}, "schedule": {"daily": True},
            "history_from": history_from(), "access": "GRANTED", "rate_limit": "1/s",
            "terms": {"storable": "CONDITIONAL", "conditions": "出典(EDINET閲覧(提出)サイト、公共データ利用規約 PDL1.0)と、加工した事実・主体を書くこと"},
        }, {
            "id": ARCHIVE, "shape": "series", "schema_version": 1,
            "title": "EDINET 書類の控え(段0)だけを取る(Data Plane には何も入れない)",
            "description": "書類一覧(日ごと)と大量保有・訂正の書類を、この提供元の隣の raw/ に控えるだけの取り込み。行は返さず、Data Plane に何も入れない。続き・caught_up は上の2つの dataset とは別。日付の範囲を手で指定して(period_from・period_to)、終わるまで繰り返す。1日の要求の上限・空きの下限・止める条件は raw/archive-limits.json と README",
            "entity": {"kind": "market"},
            "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
            "fields": [{"name": "n_archived_days", "type": "integer", "unit": "count",
                        "description": "(この dataset は行を返さない。宣言の形のための欄)"}],
            "publication": {"stamped": True, "availability": "next_day"},
            "storage": {"sealed": False}, "schedule": {"daily": False},
            "history_from": history_from(), "access": "GRANTED", "rate_limit": "1/s",
            "terms": {"storable": "CONDITIONAL", "conditions": "出典(EDINET閲覧(提出)サイト、公共データ利用規約 PDL1.0)と、加工した事実・主体を書くこと"},
        }]},
        "terms": {"compute_ok": "CONDITIONAL", "storable": "CONDITIONAL", "redistribute": "UNKNOWN",
                  "source": [{"clause": "1.1(出典の表示と加工の明示)・2.2(スクレイピング等の禁止。API は例外)・3.2(短時間の大量アクセスの禁止、利用停止)",
                              "document": "EDINET 利用規約(WZEK0030)・公共データ利用規約 第1.0版", "version": "不明", "read_on": "2026-12-28",
                              "read_by": "要約で読んだ(原文の目視は未)", "level": "SUMMARY", "basis": "READER_INFERENCE",
                              "note": "原文の人による確認は未。集計値・加工値の再配布の個別の規定は見当たらない"}]},
    }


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
            log("内部の誤り: %s" % type(error).__name__, provider.secrets.get("subscription_key"))
            reply = {"id": request_id, "error": {"code": "INTERNAL", "message": "内部の誤りです",
                                                  "retryable": False, "needs_human": False}}
        sys.stdout.write(json.dumps(reply, ensure_ascii=False) + "\n")
        sys.stdout.flush()
        if method == "shutdown":
            break


if __name__ == "__main__":
    main()
