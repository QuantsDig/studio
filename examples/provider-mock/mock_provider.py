#!/usr/bin/env python3
"""Provider Spec 0.1〜0.2 の見本プロバイダ `mock`(決定的な模擬プロバイダ)。

この1ファイルが、docs/spec/provider.md を読んだ第三者が自分のプロバイダを書くときのお手本になる。
Python の標準ライブラリだけで書いてあり、外部のSDKも通信も使わない(言語は仕様の指定ではない。
標準入力・標準出力で1行1JSONを話せれば、どの言語でもよい)。

起動(QRPが子プロセスとして起動するのと同じ形):

    python3 examples/provider-mock/mock_provider.py

QRPからの最初の要求(1行):

    {"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.1"},
     "client": {"name": "qrp", "version": "v2026.11.19.1"}, "stage": 2}}

応答(1行):

    {"id": 1, "result": {"protocol": "0.1", "provider": {"name": "mock", "version": "0.1.0"}, "epoch": "e1"}}

約束事(仕様 §2):
  * 標準出力にはメッセージ(1行1JSON)だけを書く。ログは標準エラーへ。秘密と相場の値は書かない。
  * 標準入力がEOFになったら自分で終わる(QRPが落ちたとき孤児を残さない)。
  * 金額・数量・価格は10進の文字列。時刻はUTCのRFC 3339(Z)。

このmockは決定的である: 価格は銘柄コードだけで決まり、時計は使わない(時刻は固定の起点から
要求ごとに1秒進む)。約定は `x-mock.advance` で明示的に起こす。`x-` で始まる名前は仕様上の
拡張で、知らない受け手は無視してよい。シナリオは `x-mock.scenario` で選ぶ:

    drop_next_place_reply   次の orders.place は注文を受けるが応答しない(送信の時間切れ → UNKNOWN の試験)
    duplicate_fill_event    次に約定を通知するとき、同じ約定の通知を2回出す(重複の試験)
    new_epoch               epoch を変える(再接続の試験。session の通知も出す)
    skip_seq                次の通知の seq を1つ飛ばす(落とした通知の試験。seq の穴で欠けを検出する)

合成の相場(Tick の受け渡しの試験用。形は provider.md §7 の「仮の形」で、版の約束ではない): `subscribe` で
`market.quote`(`{symbol, bid, ask, t}`)と `market.ticks`(`{symbol, price, side, size, t}`)を、通貨ペア
`USD_JPY`・`EUR_USD` について受ける。mock は時計を持たず自分では流さないので、`x-mock.tick`({"count": 1〜50})で
その数だけ、購読された鍵ごとに通知を1行ずつ流す。値と時刻(`t`)は、種(`x-mock.tick_seed`、既定 1)・通貨ペア・
何本目かだけで決まる合成で、同じ種なら同じ列になる(鍵も実時計も使わない)。通知の `data` には合成の印
`"x-synthetic": true` が付く。`x-mock.scenario` の `skip_seq`(次の通知の `seq` を1つ飛ばす)と `new_epoch` で、
欠けの検出(§7)を外から試せる。

`x-mock.catch_at`({"at": UTC の時刻 か null})は、模擬の漁獲 `mock.catch.d1` の取得元の「今」を決める。
その時刻までに公表した行だけを data.read が返す(日ごとの取り込みを、実時計なしで再現できる)。
"""

import base64
import json
import re
import sys
from datetime import datetime, timedelta, timezone

PROTOCOL_MIN = (0, 1)  # このプロバイダが話す版(MAJOR, MINOR)の範囲。
PROTOCOL_MAX = (0, 2)
VERSION = "0.2.0"
# 模擬の1分足(market.history)が始まる時刻と、1回の要求で返す最大の幅(秒)。
HISTORY_FROM = datetime(2025, 12, 1, 0, 0, 0, tzinfo=timezone.utc)
HISTORY_SPAN_S = 6 * 3600
# 模擬の系列(data.read、仕様 §3.4・§4.8): 最初の日、日数、鍵、1回の答えに入れる日数。
SERIES_FROM = datetime(2025, 1, 1, tzinfo=timezone.utc)
SERIES_DAYS = 150
SERIES_ENTITIES = ["alpha", "beta"]
SERIES_PAGE_DAYS = 60
MIN_UNIT = 100
# 合成の相場(market.quote・market.ticks。仕様 §7 の仮の形)。値は種・通貨ペア・何本目かだけで決まる整数の計算で、
# 実時計も乱数の状態も使わない(機械によらず同じ列)。価格は 1/1000 単位の整数で、10進の文字列にして流す。
TICK_FROM = datetime(2026, 1, 5, 0, 0, 0, tzinfo=timezone.utc)
TICK_STEP_MS = 250  # 何本目かから時刻 t を決める刻み
TICK_BATCH_MAX = 50  # x-mock.tick の1回で流す最大の本数(受け手が1回で溜めすぎないように)
TICK_SYMBOLS = {"USD_JPY": (150000, 0), "EUR_USD": (1080, 1)}  # (水準, 並び)
TICK_TOPICS = ("market.quote", "market.ticks")
MASK64 = (1 << 64) - 1
# 模擬の漁獲(data.read、仕様 §3.4・§4.8): 架空の港 XA-PORT の日次の漁獲量(トン)。公表の遅れ・訂正・
# 同じ時刻の2行・言い直しを含む1つの物語で、何の事実も表さない。取得元の側の物語を、公表の順に並べる:
# (観測日, 漁獲量, 公表の時刻。日本時間 2026 年、None は公表の時刻が分からない)。
# 受け取る側がその時々に何を見られるか(読める時刻の決まり)は、docs/spec/data.md 4.23 と conformance.py。
CATCH_ID = "mock.catch.d1"
CATCH_ENTITY = "XA-PORT"
CATCH_STORY = [
    ("02-27", "80", "02-27 17:00"),
    ("02-26", "70", None),
    ("03-02", "100", "03-02 17:00"),
    ("03-03", "120", "03-04 10:00"),
    ("03-02", "108", "03-05 16:00"),  # 03-02 の値の訂正(100 から 108)
    ("03-05", "60", "03-05 17:00"),  # 同じ答えの中の2行(後の行が新しい)
    ("03-05", "65", "03-05 17:00"),
    ("03-04", "95", "03-06 09:00"),
    ("03-03", "120", "03-06 09:00"),  # 同じ値の言い直し
    ("03-05", "110", "03-10 16:00"),  # 後からの訂正(65 から 110)
]
CATCH_JST = timezone(timedelta(hours=9))


def catch_published(text):
    """"03-05 17:00"(日本時間)を UTC の時刻にする。None はそのまま。"""
    if text is None:
        return None
    return datetime.strptime("2026-" + text, "%Y-%m-%d %H:%M").replace(tzinfo=CATCH_JST).astimezone(timezone.utc)


START = datetime(2026, 1, 5, 0, 0, 0, tzinfo=timezone.utc)

# 標準の `code`(仕様 §5.1)ごとの retryable / needs_human。プロバイダは必ずこの2つを書く。
ERRORS = {
    "PROTOCOL_MISMATCH": (False, False),
    "METHOD_NOT_FOUND": (False, False),
    "INVALID_PARAMS": (False, False),
    "READ_ONLY_STAGE": (False, False),
    "ORDER_NOT_ALLOWED": (False, False),
    "CANCEL_NOT_ALLOWED": (False, False),
    "ACCOUNT_AMBIGUOUS": (False, False),
    "NOT_SUPPORTED": (False, False),
}


def parse_version(text):
    major, minor = text.split(".")
    return int(major), int(minor)


def parse_day(text):
    """YYYY-MM-DD(0 埋めの10文字)だけを日付にする。strptime は 2026-3-2 も通すので、書き戻して合わなければ断る
    (文字列で範囲を比べる時に、0 埋めの有る無しで順番が狂うのを防ぐ)。"""
    day = datetime.strptime(text, "%Y-%m-%d")
    if day.strftime("%Y-%m-%d") != text:
        raise ValueError("YYYY-MM-DD ではありません")
    return day.replace(tzinfo=timezone.utc)


def parse_instant(text, fmt="%Y-%m-%dT%H:%M:%SZ"):
    """UTC の RFC 3339(秒まで、Z)だけを時刻にする。parse_day と同じ理由で、書き戻して合わなければ断る。"""
    moment = datetime.strptime(text, fmt)
    if moment.strftime(fmt) != text:
        raise ValueError("書き方が違います")
    return moment.replace(tzinfo=timezone.utc)


def parse_cursor(text):
    """このmockの cursor(「ここまで読んだ件数」の base64)。0 以上の整数でなければ断る(負の数は、配列の
    後ろからの位置になって、別の行を返してしまう)。"""
    number = base64.b64decode(text, validate=True).decode()
    if not re.fullmatch(r"[0-9]+", number):
        raise ValueError("cursor は0以上の整数の base64")
    return int(number)


def mix64(x):
    """整数だけの混ぜ関数(splitmix64)。同じ入力は、どの機械でも同じ出力。"""
    x = (x + 0x9E3779B97F4A7C15) & MASK64
    x = ((x ^ (x >> 30)) * 0xBF58476D1CE4E5B9) & MASK64
    x = ((x ^ (x >> 27)) * 0x94D049BB133111EB) & MASK64
    return x ^ (x >> 31)


def tick_values(seed, symbol, index):
    """種 seed・通貨ペア symbol の index 本目(0 から)の合成の値。(bid, ask, side, size, t)。
    bid・ask は 1/1000 単位の整数。side は取った側、size は 1000 の倍数。"""
    level, number = TICK_SYMBOLS[symbol]
    h = mix64(mix64(seed & MASK64) ^ (number << 40) ^ index)
    bid = level + h % 400
    ask = bid + 2 + (h >> 20) % 3
    side = "BUY" if (h >> 30) & 1 else "SELL"
    size = (1 + (h >> 40) % 9) * 1000
    at = TICK_FROM + timedelta(milliseconds=index * TICK_STEP_MS)
    t = at.strftime("%Y-%m-%dT%H:%M:%S.") + "%03dZ" % (at.microsecond // 1000)
    return bid, ask, side, size, t


def decimal(thousandths):
    return "%d.%03d" % divmod(thousandths, 1000)


class Mock:
    def __init__(self, out):
        self.out = out
        self.clock = 0
        self.epoch_number = 1
        self.seq = 0
        self.stage = 0
        self.subscribed = set()
        self.cash = 1_000_000
        self.positions = {}  # symbol -> 株数
        self.orders = {}  # client_id -> 注文の記録
        self.order_serial = 0
        self.fills = []
        self.drop_next_place_reply = False
        self.duplicate_fill_event = False
        self.catch_at = None  # 模擬の漁獲の取得元の「今」(UTC)。None は全部公表した後。
        self.skip_seq = False  # 次の通知の seq を1つ飛ばす(落とした通知の表し方、仕様 §7)。
        self.tick_seed = 1
        self.tick_index = {}  # 通貨ペア -> 次に流す本目(0 から)
        self.tick_keys = {topic: set() for topic in TICK_TOPICS}  # 購読された鍵

    # ---- 出力 -------------------------------------------------------------

    def now(self):
        """固定の起点から、呼ぶたびに1秒進む(実時計を使わない)。"""
        self.clock += 1
        return (START + timedelta(seconds=self.clock)).strftime("%Y-%m-%dT%H:%M:%SZ")

    def send(self, message):
        self.out.write(json.dumps(message, ensure_ascii=False, separators=(",", ":")) + "\n")
        self.out.flush()

    def ok(self, request_id, result):
        self.send({"id": request_id, "result": result})

    def fail(self, request_id, code, message, detail=None):
        retryable, needs_human = ERRORS.get(code, (False, False))
        error = {"code": code, "message": message, "retryable": retryable, "needs_human": needs_human}
        if detail is not None:
            error["detail"] = detail
        self.send({"id": request_id, "error": error})

    @property
    def epoch(self):
        return "e%d" % self.epoch_number

    def event(self, topic, data, always=False):
        """通知。購読したトピックだけ(session・attention・spec.changed は常に)。"""
        if not always and topic not in self.subscribed:
            return
        if self.skip_seq:
            self.skip_seq = False
            self.seq += 1  # この番号の通知は送れなかった、として使わない
        self.seq += 1
        self.send({"event": topic, "epoch": self.epoch, "seq": self.seq, "at": self.now(), "data": data})

    # ---- 値 ---------------------------------------------------------------

    @staticmethod
    def price(symbol):
        """銘柄コードだけで決まる価格(円)。"""
        return 1000 + (int(symbol) % 100) * 10

    @staticmethod
    def record(order):
        return dict(order)

    # ---- 宣言 -------------------------------------------------------------

    def spec(self):
        return {
            "provider": {"name": "mock", "version": VERSION},
            "protocol": {"min": "0.1", "max": "0.2"},
            "kind": "external",
            "execution": "SIMULATED",
            "connection": {"always_on": True, "planned_cuts": [], "reauth": {"every": "never", "human": False}},
            "limits": {"subscribe_lines": 10, "rate_limit": "100/s"},
            "features": {
                "accounts.list": {},
                "account.balance": {"fields": ["cash", "buying_power"], "source": "auto"},
                "account.positions": {"source": "auto"},
                "orders.list": {},
                "fills.list": {"cursor": "opaque"},
                "orders.cancel": {},
                "orders.place": {
                    "order_types": [{"kind": "MARKET", "session": "OPEN", "valid": ["DAY"]}],
                    "amend": False,
                    "idempotency": "client_id",
                    "min_unit": MIN_UNIT,
                    "odd_lot": False,
                    "partial_fills": False,
                    "cutoffs": {
                        "MARKET_OPEN": {"time": "08:55", "tz": "Asia/Tokyo", "kind": "BROKER_DEADLINE"}
                    },
                },
                "events": {"topics": ["session", "orders", "fills", "account", "market.quote", "market.ticks"]},
            },
            "markets": {
                "JP": {
                    "market.snapshot": {"access": "DENIED", "reason": "NOT_SUPPORTED", "fixable_by_user": "NO"},
                    "market.history": {"access": "DENIED", "reason": "NOT_SUPPORTED", "fixable_by_user": "NO"},
                    "market.subscribe": {"access": "DENIED", "reason": "NOT_SUPPORTED", "fixable_by_user": "NO"},
                    "orders.place": {
                        "access": "GRANTED",
                        "order_types": [{"kind": "MARKET", "session": "OPEN", "valid": ["DAY"]}],
                        "min_unit": MIN_UNIT,
                        "odd_lot": False,
                    },
                },
                # 0.2: 履歴で取れるものを datasets に事実として宣言する(仕様 §3.3)。
                "FX": {
                    # 合成の相場。mock は自分では流さず、x-mock.tick で1本ずつ流す(文書の先頭の説明)。
                    "market.subscribe": {
                        "access": "GRANTED",
                        "kinds": {"quote": {"access": "GRANTED"}, "ticks": {"access": "GRANTED"}},
                        "x-synthetic": True,
                        "x-note": "合成の値(実在の相場ではない)。仮の形: market.quote {symbol, bid, ask, t}・market.ticks {symbol, price, side, size, t}。x-mock.tick で流す",
                    },
                    "market.history": {
                        "access": "GRANTED",
                        "rate_limit": "100/s",
                        "datasets": [
                            {
                                "id": "fx.m1",
                                "shape": "bar",
                                "class": "FX",
                                "symbols": ["USD_JPY", "EUR_USD"],
                                "granularity": {
                                    "MIN1": {"from": HISTORY_FROM.strftime("%Y-%m-%dT%H:%M:%SZ"),
                                             "max_span_s": HISTORY_SPAN_S}
                                },
                                "sides": ["BID", "ASK"],
                                "fields": [],
                                # 模擬の値なので保存してよい(口座全体の terms を上書きする)。
                                "terms": {"storable": "YES"},
                            }
                        ],
                    }
                },
            },
            # 0.4: 市場に属さないデータを data.datasets に事実として宣言する(仕様 §3.4)。
            "data": {
                "access": "GRANTED",
                "rate_limit": "100/s",
                "datasets": [
                    {
                        "id": "mock.series.d1",
                        "shape": "series",
                        "schema_version": 1,
                        "title": "模擬の日次の系列",
                        "description": "鍵と日付だけで決まる合成の値。動作確認用で、何の事実も表さない。",
                        "entity": {"kind": "custom"},
                        "period": {"kind": "date", "zone": "UTC", "frequency": "P1D"},
                        "fields": [
                            {"name": "level", "type": "decimal", "unit": "index", "description": "合成の水準"},
                            {"name": "count", "type": "integer", "unit": "count", "description": "合成の件数"},
                        ],
                        # 行に公表時刻を付ける。翌日から読んでよい。
                        "publication": {"stamped": True, "availability": "next_day"},
                        "storage": {"sealed": False},
                        "schedule": {"daily": True},
                        "history_from": SERIES_FROM.strftime("%Y-%m-%d"),
                        # 模擬の値なので保存してよい(口座全体の terms を上書きする)。
                        "terms": {"storable": "YES"},
                    },
                    {
                        "id": CATCH_ID,
                        "shape": "series",
                        "schema_version": 1,
                        "title": "模擬の漁獲量",
                        "description": "架空の港の日次の漁獲量。公表の遅れ・訂正・言い直しを含む物語で、動作確認用。何の事実も表さない。",
                        "entity": {"kind": "custom"},
                        "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
                        "fields": [
                            {"name": "catch_t", "type": "decimal", "unit": "t", "description": "合成の漁獲量"},
                        ],
                        # 行に公表の時刻を付け(分からない行は付けない)、公表した時から読んでよい。
                        "publication": {"stamped": True, "availability": "instant"},
                        "storage": {"sealed": False},
                        "schedule": {"daily": True},
                        "history_from": "2026-02-26",
                        "terms": {"storable": "YES"},
                    },
                ],
            },
            "rules": {"ruleset": "RATE"},
            # 口座の決まり(provider.md §3.5)。模擬の値で、どの会社のものでもない。
            "account_rules": {
                "margin": {"margin_rate": 0.30, "min_margin_jpy": 300000, "maintenance_rate": 0.20,
                           "interest_rate": 0.03, "term_months": 6},
                "as_of": "2026-12-13",
            },
            "terms": {
                "compute_ok": "YES",
                "storable": "NO",
                "retention_days": None,
                "derived_storable": {"aggregate_bars": "NO", "statistics": "NO"},
                "delete_on_cancel": "NONE",
                "redistribute": "NO",
                "ai_use": "NO",
                "source": [
                    {
                        "clause": "なし(模擬のデータ)",
                        "document": "mock",
                        "version": VERSION,
                        "read_on": "2026-11-19",
                        "read_by": "mock の作者",
                        "level": "TEXT",
                        "basis": "QUOTE",
                    }
                ],
            },
        }

    # ---- メソッド ---------------------------------------------------------

    def handle(self, message):
        request_id = message.get("id")
        method = message.get("method")
        params = message.get("params") or {}
        if not isinstance(method, str) or not isinstance(params, dict):
            return self.fail(request_id, "INVALID_PARAMS", "method は文字列、params はオブジェクト")
        handler = getattr(self, "m_" + method.replace(".", "_").replace("-", "_"), None)
        if handler is None:
            return self.fail(request_id, "METHOD_NOT_FOUND", "未知のメソッド: " + method)
        return handler(request_id, params)

    def m_hello(self, request_id, params):
        asked = params.get("protocol") or {}
        try:
            low, high = parse_version(asked["min"]), parse_version(asked["max"])
        except (KeyError, ValueError, AttributeError):
            return self.fail(request_id, "INVALID_PARAMS", "protocol は {min, max}")
        # 同じ MAJOR の中で共通する最大の MINOR。
        chosen = min(high, PROTOCOL_MAX)
        if chosen < max(low, PROTOCOL_MIN) or low[0] != PROTOCOL_MIN[0]:
            return self.fail(
                request_id,
                "PROTOCOL_MISMATCH",
                "話せる版の範囲が重なりません",
                {"provider": {"min": "0.1", "max": "0.2"}},
            )
        self.stage = int(params.get("stage", 0))
        self.ok(
            request_id,
            {
                "protocol": "%d.%d" % chosen,
                "provider": {"name": "mock", "version": VERSION},
                "epoch": self.epoch,
                "instance": {"id": "mock-1", "started_at": START.strftime("%Y-%m-%dT%H:%M:%SZ")},
                "now": self.now(),
            },
        )

    def m_spec(self, request_id, params):
        self.ok(request_id, self.spec())

    def m_ping(self, request_id, params):
        self.ok(request_id, {"at": self.now()})

    def m_shutdown(self, request_id, params):
        self.ok(request_id, {})
        sys.exit(0)

    def m_accounts_list(self, request_id, params):
        # 見える口座の一覧。模擬口座1つ。取れない欄(trade_access)は省く。
        self.ok(
            request_id,
            {
                "accounts": [
                    {
                        "account": "MOCK-1",
                        "label": "mock",
                        "env": "SIMULATED",
                        "currencies": ["JPY"],
                        "base_currency": "JPY",
                        "identified": True,
                        "unavailable": {"trade_access": "NOT_SUPPORTED"},
                    }
                ],
                "as_of": self.now(),
            },
        )

    def m_account_balance(self, request_id, params):
        self.ok(
            request_id,
            {
                "balances": [{"currency": "JPY", "cash": str(self.cash), "buying_power": str(self.cash)}],
                "as_of": self.now(),
                "method": "auto",
            },
        )

    def m_account_positions(self, request_id, params):
        positions = [
            {
                "instrument": {"market": "JP", "symbol": symbol},
                "quantity": str(quantity),
                "avg_price": str(self.price(symbol)),
                "currency": "JPY",
            }
            for symbol, quantity in sorted(self.positions.items())
            if quantity
        ]
        self.ok(request_id, {"positions": positions, "as_of": self.now()})

    def m_orders_place(self, request_id, params):
        # 段階の強制: プロバイダは QRP を信用せず、自分でも書き込みを拒否する(仕様 §5.2)。
        if self.stage < 2:
            return self.fail(request_id, "READ_ONLY_STAGE", "この接続は読み取りの段階です")
        client_id = params.get("client_id")
        if not isinstance(client_id, str) or not client_id:
            return self.fail(request_id, "INVALID_PARAMS", "client_id が要ります")
        # 冪等: 同じ client_id なら新しく出さず、既存の記録を返す。
        if client_id in self.orders:
            return self.ok(request_id, self.record(self.orders[client_id]))
        instrument = params.get("instrument") or {}
        order_type = params.get("order_type") or {}
        symbol = str(instrument.get("symbol", ""))
        if not symbol.isdigit() or instrument.get("market") != "JP":
            return self.fail(request_id, "ORDER_NOT_ALLOWED", "JP の数字の銘柄コードだけ")
        if params.get("side") not in ("BUY", "SELL"):
            return self.fail(request_id, "INVALID_PARAMS", "side は BUY か SELL")
        if (order_type.get("kind"), order_type.get("session"), order_type.get("valid")) != (
            "MARKET",
            "OPEN",
            "DAY",
        ):
            return self.fail(request_id, "ORDER_NOT_ALLOWED", "宣言した order_types 以外は受けません")
        try:
            quantity = int(params.get("quantity"))
        except (TypeError, ValueError):
            return self.fail(request_id, "INVALID_PARAMS", "quantity は整数の文字列")
        if quantity <= 0 or quantity % MIN_UNIT:
            return self.fail(request_id, "ORDER_NOT_ALLOWED", "数量は %d の倍数" % MIN_UNIT)
        self.order_serial += 1
        order = {
            "client_id": client_id,
            "broker_order_id": "B%04d" % self.order_serial,
            "instrument": {"market": "JP", "symbol": symbol},
            "side": params["side"],
            "quantity": str(quantity),
            "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"},
            "state": "PENDING",
            "filled_quantity": "0",
            "updated_at": self.now(),
            "decision_day": params.get("decision_day"),
        }
        self.orders[client_id] = order
        self.event("orders", self.record(order))
        if self.drop_next_place_reply:
            # 注文は受けたが応答しない。QRPは UNKNOWN として扱い、orders.list で確かめる(仕様 §5.3)。
            self.drop_next_place_reply = False
            return None
        self.ok(request_id, self.record(order))

    def m_orders_cancel(self, request_id, params):
        if self.stage < 2:
            return self.fail(request_id, "READ_ONLY_STAGE", "この接続は読み取りの段階です")
        order = self.orders.get(params.get("client_id"))
        if order is None:
            return self.fail(request_id, "INVALID_PARAMS", "その client_id の注文はありません")
        if order["state"] != "PENDING":
            return self.fail(request_id, "CANCEL_NOT_ALLOWED", "取消できない状態: " + order["state"])
        order["state"] = "CANCELLED"
        order["updated_at"] = self.now()
        self.event("orders", self.record(order))
        self.ok(request_id, self.record(order))

    def m_orders_list(self, request_id, params):
        wanted = params.get("client_id")
        orders = [self.record(o) for o in self.orders.values() if wanted in (None, o["client_id"])]
        self.ok(request_id, {"orders": orders, "as_of": self.now()})

    def m_fills_list(self, request_id, params):
        cursor = params.get("cursor")
        start = 0
        if cursor is not None:
            try:
                start = parse_cursor(cursor)
            except (ValueError, TypeError):
                return self.fail(request_id, "INVALID_PARAMS", "cursor が読めません")
        # cursor は不透明: 受け手は中身を解釈しない。このmockは「ここまで読んだ件数」をbase64で包む。
        result = {
            "fills": self.fills[start:],
            "next_cursor": base64.b64encode(str(len(self.fills)).encode()).decode(),
        }
        self.ok(request_id, result)

    def m_data_read(self, request_id, params):
        """観測の行(仕様 §4.8)。値は鍵と日付だけで決まる。

        cursor で頼まれたら公表の順に続きを返し、期間で頼まれたら period の昇順で返す。
        言われていない値は入れない(10日ごとに count を省く)。
        """
        if params.get("dataset") == CATCH_ID:
            return self.read_catch(request_id, params)
        if params.get("dataset") != "mock.series.d1":
            return self.fail(request_id, "NOT_SUPPORTED", "この dataset は宣言していない")
        first, last = 0, SERIES_DAYS
        try:
            for key in ("period_from", "period_to"):
                if params.get(key) is not None:
                    day = parse_day(params[key])
                    index = max(0, min(SERIES_DAYS, (day - SERIES_FROM).days))
                    if key == "period_from":
                        first = index
                    else:
                        last = index
            if params.get("cursor") is not None:
                first = max(first, parse_cursor(params["cursor"]))
        except (ValueError, TypeError):
            return self.fail(request_id, "INVALID_PARAMS", "period_from・period_to は YYYY-MM-DD、cursor は前の答えの next_cursor")
        if params.get("period_from") is not None and params.get("period_to") is not None and first >= last \
                and parse_day(params["period_from"]) >= parse_day(params["period_to"]):
            return self.fail(request_id, "INVALID_PARAMS", "period_from < period_to")
        stop = min(last, first + SERIES_PAGE_DAYS)
        rows = []
        for index in range(first, stop):
            day = SERIES_FROM + timedelta(days=index)
            for number, entity in enumerate(SERIES_ENTITIES):
                fields = {"level": "%d.%02d" % divmod(10000 + (index * 37 + number * 911) % 500, 100)}
                if index % 10:
                    fields["count"] = str((index * 7 + number) % 50)
                rows.append({
                    "entity": entity,
                    "period": day.strftime("%Y-%m-%d"),
                    "fields": fields,
                    # 翌日の 06:00 UTC に公表したことにする。
                    "published_at": (day + timedelta(days=1, hours=6)).strftime("%Y-%m-%dT%H:%M:%SZ"),
                    "source_ref": "mock:%s:%d" % (entity, index),
                })
        self.ok(request_id, {
            "rows": rows,
            "next_cursor": base64.b64encode(str(stop).encode()).decode(),
            "complete": stop >= last,
        })

    def read_catch(self, request_id, params):
        """模擬の漁獲(CATCH_STORY)。取得元の「今」(`x-mock.catch_at`)までに公表した行だけを、公表の順に返す。
        `x-mock.catch_at` を一度も言われていなければ、全部公表した後。cursor は返した行の数。期間で頼まれたら
        period_from <= period < period_to の行を period の昇順で返す(同じ観測日は公表の順のまま)。"""
        try:
            first = 0
            if params.get("cursor") is not None:
                first = parse_cursor(params["cursor"])
            frm = parse_day(params["period_from"]) if params.get("period_from") is not None else None
            to = parse_day(params["period_to"]) if params.get("period_to") is not None else None
        except (ValueError, TypeError):
            return self.fail(request_id, "INVALID_PARAMS", "period_from・period_to は YYYY-MM-DD、cursor は前の答えの next_cursor")
        if frm is not None and to is not None and frm >= to:
            return self.fail(request_id, "INVALID_PARAMS", "period_from < period_to")
        # 公表の順なので、公表済みの行は先頭からの並び。公表の時刻が分からない行は、いつでも出す。
        known = 0
        for _, _, text in CATCH_STORY:
            published = catch_published(text)
            if published is not None and self.catch_at is not None and published > self.catch_at:
                break
            known += 1
        rows = []
        for index in range(min(first, known), known):
            day, tonnes, text = CATCH_STORY[index]
            period = "2026-" + day
            observed = parse_day(period)
            if (frm is not None and observed < frm) or (to is not None and observed >= to):
                continue
            row = {"entity": CATCH_ENTITY, "period": period, "fields": {"catch_t": tonnes},
                   "source_ref": "mock:catch:r%d" % (index + 1)}
            published = catch_published(text)
            if published is not None:
                row["published_at"] = published.strftime("%Y-%m-%dT%H:%M:%SZ")
            rows.append(row)
        if frm is not None or to is not None:
            rows.sort(key=lambda row: row["period"])
        self.ok(request_id, {
            "rows": rows,
            "next_cursor": base64.b64encode(str(known).encode()).decode(),
            "complete": True,
        })

    def m_market_history(self, request_id, params):
        """1分足の履歴(仕様 §4.5)。値は通貨ペアと時刻だけで決まる。週末は行を作らない。"""
        fmt = "%Y-%m-%dT%H:%M:%SZ"
        try:
            start = parse_instant(params["from"], fmt)
            end = parse_instant(params["to"], fmt)
        except (KeyError, ValueError, TypeError):
            return self.fail(request_id, "INVALID_PARAMS", "from と to は UTC の RFC 3339")
        if params.get("dataset") != "fx.m1" or params.get("granularity") != "MIN1":
            return self.fail(request_id, "NOT_SUPPORTED", "この dataset・足は宣言していない")
        base = {"USD_JPY": 150000, "EUR_USD": 1080}.get(params.get("symbol"))
        if base is None:
            return self.fail(request_id, "INVALID_PARAMS", "宣言した symbols にない")
        if start.second or end.second or start >= end:
            return self.fail(request_id, "INVALID_PARAMS", "from < to、どちらも分の始まり")
        # 1回で返すのは max_span_s まで。残りがあれば next_from で続きを知らせる。
        stop = min(end, start + timedelta(seconds=HISTORY_SPAN_S))
        # 模擬の「今」より前の足だけが確定している。
        final = START + timedelta(seconds=self.clock - self.clock % 60)
        rows = []
        at = max(start, HISTORY_FROM)
        while at < stop:
            if at.weekday() < 5:
                minute = int((at - HISTORY_FROM).total_seconds()) // 60
                level = base + (minute * 37) % 400
                def side(offset):
                    return ["%d.%03d" % divmod(level + offset + step, 1000) for step in (0, 12, -11, 3)]
                rows.append({"t": at.strftime(fmt), "bid": side(0), "ask": side(2)})
            at += timedelta(minutes=1)
        result = {"rows": rows, "final_through": final.strftime(fmt)}
        if stop < end:
            result["next_from"] = stop.strftime(fmt)
        self.ok(request_id, result)

    def m_subscribe(self, request_id, params):
        granted, denied = [], []
        for entry in params.get("topics") or []:
            topic = entry.get("topic") if isinstance(entry, dict) else None
            if topic in TICK_TOPICS:
                # 合成の相場(仮の形)。鍵は通貨ペア。言わなければ宣言した全部。
                if self.stage < 1:
                    denied.append({"topic": topic, "reason": "READ_ONLY_STAGE"})
                    continue
                asked = entry.get("keys")
                keys = list(TICK_SYMBOLS) if asked is None else asked
                if not isinstance(keys, list) or not keys or any(key not in TICK_SYMBOLS for key in keys):
                    denied.append({"topic": topic, "reason": "INVALID_PARAMS"})
                    continue
                self.subscribed.add(topic)
                self.tick_keys[topic].update(keys)
                granted.append({"topic": topic, "keys": sorted(keys)})
            elif topic in ("orders", "fills", "account"):
                self.subscribed.add(topic)
                granted.append(topic)
            else:
                denied.append({"topic": topic, "reason": "NOT_SUPPORTED"})
        self.ok(request_id, {"granted": granted, "denied": denied})

    def m_unsubscribe(self, request_id, params):
        for entry in params.get("topics") or []:
            topic = entry.get("topic") if isinstance(entry, dict) else None
            self.subscribed.discard(topic)
            if topic in self.tick_keys:
                self.tick_keys[topic].clear()
        self.ok(request_id, {})

    # ---- 拡張(x- で始まる名前。仕様上、知らない受け手は無視してよい) --------

    def m_x_mock_advance(self, request_id, params):
        """次の寄付きを進め、PENDING の注文を全部、銘柄コードだけで決まる価格で約定させる。"""
        done = []
        for order in self.orders.values():
            if order["state"] != "PENDING":
                continue
            symbol = order["instrument"]["symbol"]
            quantity = int(order["quantity"])
            price = self.price(symbol)
            sign = 1 if order["side"] == "BUY" else -1
            self.cash -= sign * quantity * price
            self.positions[symbol] = self.positions.get(symbol, 0) + sign * quantity
            order["state"] = "FILLED"
            order["filled_quantity"] = order["quantity"]
            order["avg_price"] = str(price)
            order["updated_at"] = self.now()
            fill = {
                "fill_id": "F%04d" % (len(self.fills) + 1),
                "broker_order_id": order["broker_order_id"],
                "client_id": order["client_id"],
                "instrument": order["instrument"],
                "side": order["side"],
                "quantity": order["quantity"],
                "price": str(price),
                "fee": "0",
                "at": order["updated_at"],
            }
            self.fills.append(fill)
            self.event("orders", self.record(order))
            self.event("fills", fill)
            if self.duplicate_fill_event:
                self.event("fills", fill)  # 重複: 受け手は fill_id で除く
            done.append(order["client_id"])
        self.duplicate_fill_event = False
        self.ok(request_id, {"filled": done})

    def m_x_mock_catch_at(self, request_id, params):
        """模擬の漁獲(CATCH_ID)の取得元の「今」を、UTC の時刻で決める。この時刻までに公表した行だけを、
        data.read が返す。null で、全部公表した後に戻る。受け取る側の読める時刻の検査(conformance.py の
        13)が、日ごとの取り込みを実時計なしで再現するために使う。"""
        at = params.get("at")
        if at is None:
            self.catch_at = None
        else:
            try:
                self.catch_at = parse_instant(at)
            except (ValueError, TypeError):
                return self.fail(request_id, "INVALID_PARAMS", "at は UTC の RFC 3339(秒まで、Z)か null")
        self.ok(request_id, {"at": at})

    def m_x_mock_tick(self, request_id, params):
        """合成の相場を、購読された鍵ごとに count 本(1〜TICK_BATCH_MAX、既定 1)流す。1本は、その通貨ペアの
        index 本目の値で、market.quote(購読していれば)と market.ticks(購読していれば)を1行ずつ。通貨ペアは
        並び順(USD_JPY、EUR_USD)。値は種(x-mock.tick_seed)・通貨ペア・何本目かだけで決まる。"""
        count = params.get("count", 1)
        if isinstance(count, bool) or not isinstance(count, int) or not 1 <= count <= TICK_BATCH_MAX:
            return self.fail(request_id, "INVALID_PARAMS", "count は 1 以上 %d 以下の整数" % TICK_BATCH_MAX)
        symbols = [name for name in TICK_SYMBOLS if any(name in keys for keys in self.tick_keys.values())]
        emitted = 0
        for _ in range(count):
            for symbol in symbols:
                index = self.tick_index.get(symbol, 0)
                bid, ask, side, size, t = tick_values(self.tick_seed, symbol, index)
                self.tick_index[symbol] = index + 1
                if symbol in self.tick_keys["market.quote"]:
                    self.event("market.quote", {"symbol": symbol, "bid": decimal(bid), "ask": decimal(ask),
                                                "t": t, "x-synthetic": True})
                    emitted += 1
                if symbol in self.tick_keys["market.ticks"]:
                    price = ask if side == "BUY" else bid  # 取った側が、買いなら売り気配、売りなら買い気配に当たる
                    self.event("market.ticks", {"symbol": symbol, "price": decimal(price), "side": side,
                                                "size": str(size), "t": t, "x-synthetic": True})
                    emitted += 1
        self.ok(request_id, {"emitted": emitted, "next": dict(self.tick_index)})

    def m_x_mock_tick_seed(self, request_id, params):
        """種を決め、何本目かを 0 に戻す(同じ種からは、同じ列が最初から出る)。"""
        seed = params.get("seed", 1)
        if isinstance(seed, bool) or not isinstance(seed, int) or not 0 <= seed < (1 << 63):
            return self.fail(request_id, "INVALID_PARAMS", "seed は 0 以上の整数")
        self.tick_seed = seed
        self.tick_index = {}
        self.ok(request_id, {"seed": seed})

    def m_x_mock_scenario(self, request_id, params):
        name = params.get("name")
        if name == "drop_next_place_reply":
            self.drop_next_place_reply = True
        elif name == "duplicate_fill_event":
            self.duplicate_fill_event = True
        elif name == "skip_seq":
            self.skip_seq = True
        elif name == "new_epoch":
            self.epoch_number += 1
            self.seq = 0
            self.event(
                "session",
                {"layer": 1, "state": "UP", "since": self.now(), "reason": "RECONNECTED",
                 "needs_human": False, "retryable": False, "planned": False},
                always=True,
            )
        else:
            return self.fail(request_id, "INVALID_PARAMS", "未知のシナリオ")
        self.ok(request_id, {"scenario": name})


def utf8_stdio():
    """標準入出力を UTF-8 にする(必須)。規格のメッセージは UTF-8 の1行(Provider Spec §2.1)だが、
    Python は端末でない標準入出力をその機械の既定の文字コードで開く(日本語の Windows では cp932)。
    そのままだと、日本語を含む行を QRP が読めず、接続が始まらない。改行も "\n" のままにする。"""
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stderr.reconfigure(encoding="utf-8", errors="backslashreplace")


def main():
    utf8_stdio()
    mock = Mock(sys.stdout)
    for line in sys.stdin:  # EOF でループを抜けて終わる(必須)
        line = line.strip()
        if not line:
            continue
        try:
            message = json.loads(line)
        except ValueError:
            mock.fail(None, "INVALID_PARAMS", "JSONではありません")
            continue
        if not isinstance(message, dict):
            mock.fail(None, "INVALID_PARAMS", "オブジェクトではありません")
            continue
        mock.handle(message)


if __name__ == "__main__":
    main()
