#!/usr/bin/env python3
"""provider.py の試験(合成の一覧・合成の書類だけ。実際の EDINET へは通信しない)。

止まった EDINET 役の小さなサーバー(127.0.0.1)を立てて、提供元を別のプロセスで動かし、
控え(段0)・索引の行(段1)・間隔・再試行・「キーも URL も、どこにも書かれない」ことを確かめる。
実行: python3 examples/provider-edinet/edinet_test.py
"""

import base64
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlparse

HERE = os.path.dirname(os.path.abspath(__file__))
PROVIDER = os.path.join(HERE, "provider.py")
KEY = "SYNTHKEY-0123456789abcdef"  # 合成の値(実在のキーではない)


def item(doc_id, doc_type, subject, submit, parent=None, withdrawal="0"):
    return {"docID": doc_id, "docTypeCode": doc_type, "subjectEdinetCode": subject, "issuerEdinetCode": subject,
            "submitDateTime": submit, "parentDocID": parent, "withdrawalStatus": withdrawal, "filerName": "合成の提出者",
            "xbrlFlag": "1"}


class Fake(BaseHTTPRequestHandler):
    """合成の EDINET。state: lists(日→results)・fail(経路→応答の列)・requests(受けた要求の記録)。"""
    state = None

    def log_message(self, *args):
        pass

    def do_GET(self):
        state = Fake.state
        parsed = urlparse(self.path)
        query = parse_qs(parsed.query)
        state["requests"].append({"path": parsed.path, "query": query, "at": time.monotonic()})
        if state.get("delay"):
            time.sleep(state["delay"])
        if state.get("delay_docs") and parsed.path.startswith("/api/v2/documents/"):
            time.sleep(state["delay_docs"])
        if query.get("Subscription-Key") != [KEY]:
            # 本物と同じく、失敗の本文に、受けた URL をそのまま書く(提供元がそれを外に出さないかを見る)。
            return self.reply_json({"statusCode": 401, "message": "Access denied: " + self.path})
        queue = state["fail"].get(parsed.path)
        if queue:
            code = queue.pop(0)
            if code == "drop":
                self.connection.close()
                return
            if code is not None:
                self.send_response(code)
                self.send_header("Content-Type", "text/plain")
                body = ("echo " + self.path).encode()
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
        if parsed.path == "/api/v2/documents.json":
            day = query["date"][0]
            results = state["lists"].get(day, [])
            return self.reply_json({"metadata": {"status": "200", "message": "OK", "resultset": {"count": len(results)}},
                                    "results": results})
        if parsed.path.startswith("/api/v2/documents/"):
            doc_id = parsed.path.rsplit("/", 1)[1]
            if doc_id in state["expired"]:
                return self.reply_json({"statusCode": 404, "message": "not found " + self.path})
            body = b"PK-synthetic-zip-" + doc_id.encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(body)))
            try:
                self.end_headers()
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                pass  # 試験が相手のプロセスをいきなり止めた時
            return
        self.send_response(404)
        self.end_headers()

    def reply_json(self, data):
        body = json.dumps(data, ensure_ascii=False).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Peer:
    def __init__(self, url, raw, extra=None, secrets=True, key=KEY):
        env = dict(os.environ, EDINET_BASE_URL=url, EDINET_RAW_DIR=raw, EDINET_TEST_GAP_S="0", EDINET_TEST_WAITS="0,0,0")
        env.update(extra or {})
        self.proc = subprocess.Popen([sys.executable, "-I", PROVIDER], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE, env=env, encoding="utf-8")
        self.serial = 0
        self.replies = []
        hello = {"protocol": {"min": "0.1", "max": "0.2"}, "client": {"name": "t", "version": "v"}, "stage": 1}
        if secrets:
            hello["secrets"] = {"subscription_key": key}
        self.call("hello", hello)

    def call(self, method, params=None):
        self.serial += 1
        self.proc.stdin.write(json.dumps({"id": self.serial, "method": method, "params": params or {}}) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        self.replies.append(line)
        return json.loads(line)

    def close(self):
        try:
            self.call("shutdown")
        except Exception:
            pass
        self.proc.stdin.close()
        self.stderr = self.proc.stderr.read()
        self.proc.wait(timeout=10)


def tree_bytes(root):
    out = {}
    for base, _, names in os.walk(root):
        for name in names:
            path = os.path.join(base, name)
            with open(path, "rb") as handle:
                out[os.path.relpath(path, root)] = handle.read()
    return out


class EdinetTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.raw = os.path.join(self.tmp.name, "raw")
        Fake.state = {
            "requests": [], "fail": {}, "expired": set(),
            "lists": {
                "2026-12-01": [item("S1000001", "350", "E00001", "2026-12-01 10:00"),
                               item("S1000002", "350", "E00001", "2026-12-01 15:30"),
                               item("S1000003", "120", "E00009", "2026-12-01 09:00"),  # 有報: 対象外
                               item("S1000004", "350", "E00002", "2026-12-01 11:00")],
                "2026-12-02": [item("S1000005", "360", "E00001", "2026-12-02 16:00", parent="S1000001"),
                               item("S1000006", "350", "E00001", "2026-12-02 09:15", withdrawal="1")],
            },
        }
        self.server = HTTPServer(("127.0.0.1", 0), Fake)
        self.url = "http://127.0.0.1:%d" % self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.peers = []

    def tearDown(self):
        for peer in self.peers:
            peer.close()
        self.server.shutdown()
        self.tmp.cleanup()

    def open(self, **kwargs):
        peer = Peer(self.url, self.raw, **kwargs)
        self.peers.append(peer)
        return peer

    def read(self, peer, **params):
        base = {"dataset": "filings_index.d1", "period_from": "2026-12-01", "period_to": "2026-12-03"}
        base.update(params)
        return peer.call("data.read", base)

    # ---- 口座の機能を持たない(データだけの提供元。宣言しない物は呼ばれても知らないと答える) ----

    def test_00_no_account_feature_is_declared_or_answered(self):
        peer = self.open()
        self.assertEqual(peer.call("spec")["result"]["features"], {})
        for method in ("accounts.list", "orders.list", "fills.list"):
            self.assertEqual(peer.call(method)["error"]["code"], "METHOD_NOT_FOUND", method)
        # 注文の道は、元から読み取りだけと答える。
        self.assertEqual(peer.call("orders.place")["error"]["code"], "READ_ONLY_STAGE")

    # ---- 宣言 ----

    def test_01_the_declaration_has_the_key_field_and_three_datasets(self):
        manifest = json.load(open(os.path.join(HERE, "provider.json"), encoding="utf-8"))
        self.assertEqual([(p["name"], p["kind"]) for p in manifest["params"]], [("subscription_key", "secret")])
        self.assertEqual(manifest["hosts"], ["api.edinet-fsa.go.jp"])
        spec = self.open().call("spec")["result"]
        self.assertEqual([d["id"] for d in spec["data"]["datasets"]], ["filings_index.d1", "list_coverage.d1", "archive_raw.d1"])

    def test_02_no_key_asks_a_person(self):
        peer = self.open(secrets=False)
        error = self.read(peer)["error"]
        self.assertEqual((error["code"], error["needs_human"]), ("AUTH_REQUIRED", True))
        self.assertEqual(Fake.state["requests"], [])

    # ---- 段0 控え・段1 索引 ----

    def test_03_lists_and_only_the_wanted_documents_are_kept_as_they_came(self):
        peer = self.open()
        reply = self.read(peer)
        self.assertNotIn("error", reply)
        files = tree_bytes(self.raw)
        docs = sorted(name for name in files if name.startswith("docs"))
        self.assertEqual([os.path.basename(d) for d in docs],
                         ["S1000001.type1.zip", "S1000002.type1.zip", "S1000004.type1.zip", "S1000005.type1.zip", "S1000006.type1.zip"])
        self.assertEqual(files[os.path.join("docs", "S1000001.type1.zip")], b"PK-synthetic-zip-S1000001")
        self.assertEqual(len([n for n in files if n.startswith("lists")]), 2)
        self.assertNotIn("S1000003", "".join(files))  # 有報は取らない

    def test_04_rows_count_per_company_and_day_and_wait_for_the_last_filing(self):
        rows = {(r["entity"], r["period"]): r for r in self.read(self.open())["result"]["rows"]}
        first = rows[("E00001", "2026-12-01")]
        self.assertEqual(first["fields"], {"n_reports": "2", "n_corrections": "0", "n_withdrawal_notices": "0",
                                           "n_observed_live": "0", "n_backfilled": "2", "n_unreadable_in_day": "0"})
        self.assertNotIn("published_at", first)  # 後から取った書類を含む行に公表時刻は付けない(test_23)
        second = rows[("E00001", "2026-12-02")]
        self.assertEqual((second["fields"]["n_corrections"], second["fields"]["n_withdrawal_notices"]), ("1", "1"))
        self.assertNotIn(("E00009", "2026-12-01"), rows)

    def test_05_reading_again_changes_nothing_that_was_kept(self):
        peer = self.open()
        self.read(peer)
        before = tree_bytes(self.raw)
        count = len(Fake.state["requests"])
        self.read(peer)
        after = tree_bytes(self.raw)
        for name, data in before.items():
            if name.endswith((".jsonl", ".log")):
                self.assertTrue(after[name].startswith(data), name)  # 索引・記録・ログは足すだけ(前の行を変えない)
            elif name == "last-request.json":
                continue  # 控えではなく、作り直す小さな状態(最後の要求の時刻)
            else:
                self.assertEqual(after[name], data, name)  # 控えたファイルは書き換えない
        docs = [r for r in Fake.state["requests"][count:] if r["path"].startswith("/api/v2/documents/")]
        self.assertEqual(docs, [], "控えた書類を取り直さない")

    def test_06_a_later_change_in_the_list_is_kept_as_another_version_and_a_new_row(self):
        peer = self.open()
        self.read(peer)
        Fake.state["lists"]["2026-12-01"][0]["withdrawalStatus"] = "2"  # 後から取り下げられた
        reply = self.read(peer, period_to="2026-12-02")
        names = [n for n in tree_bytes(self.raw) if n.startswith("lists") and "2026-12-01" in n]
        self.assertEqual(len(names), 2, "前の一覧も残す")
        row = [r for r in reply["result"]["rows"] if r["entity"] == "E00001"][0]
        self.assertNotIn("n_marked_withdrawn", row["fields"], "取得した時点の取下げの印は、その日に知られていたことではないので系列に入れない")
        self.assertEqual(row["fields"]["n_reports"], "2")

    def test_07_an_expired_document_is_noted_and_the_rest_go_on(self):
        Fake.state["expired"].add("S1000002")
        peer = self.open()
        self.assertNotIn("error", self.read(peer))
        index = [json.loads(l) for l in open(os.path.join(self.raw, "index.jsonl"), encoding="utf-8")]
        self.assertEqual([r["docID"] for r in index if r["kind"] == "doc_missing"], ["S1000002"])
        self.assertTrue(os.path.exists(os.path.join(self.raw, "docs", "S1000004.type1.zip")))

    def test_08_a_call_over_its_time_returns_where_to_go_on(self):
        # 時間が 0 でも、1件は必ず進める。日の途中でも書類と書類の間で返し、その日は済みにしない(cursor は「日+件数」)。
        peer = self.open(extra={"EDINET_TEST_BUDGET_S": "0"})
        first = self.read(peer)["result"]
        self.assertFalse(first["complete"])
        self.assertEqual(first["rows"], [])  # 途中の日の行は、日が済むまで返さない
        self.assertEqual(base64.b64decode(first["next_cursor"]).decode(), "2026-12-01+1")
        state = json.load(open(os.path.join(self.raw, "archive-state.json"), encoding="utf-8")) if os.path.exists(
            os.path.join(self.raw, "archive-state.json")) else {}
        self.assertEqual(state, {})  # filings_index.d1 は控えの状態を書かない(archive_raw.d1 だけ)
        rows, cursor, seen_cursors = [], first["next_cursor"], [first["next_cursor"]]
        for _ in range(30):
            reply = peer.call("data.read", {"dataset": "filings_index.d1", "cursor": cursor, "period_to": "2026-12-03"})["result"]
            rows.extend(reply["rows"])
            if reply["complete"]:
                break
            self.assertNotIn(reply["next_cursor"], seen_cursors, "cursor が動かない(本体はこれを誤りとして止める)")
            seen_cursors.append(reply["next_cursor"])
            cursor = reply["next_cursor"]
        else:
            self.fail("続きが終わらない")
        self.assertEqual({r["period"] for r in rows}, {"2026-12-01", "2026-12-02"})
        # 全部が済んでも、書類は1回ずつしか取っていない(取れた書類は取り直さない)。
        fetched = [r["path"] for r in Fake.state["requests"] if r["path"].startswith("/api/v2/documents/")]
        self.assertEqual(len(fetched), len(set(fetched)), fetched)
        # 分けずに1回で流した時と同じ行になる。
        whole_raw = os.path.join(self.tmp.name, "whole")
        whole = Peer(self.url, whole_raw)
        self.peers.append(whole)
        full = whole.call("data.read", {"dataset": "filings_index.d1", "period_from": "2026-12-01", "period_to": "2026-12-03"})["result"]
        key = lambda r: (r["period"], r["entity"])
        self.assertEqual(sorted(rows, key=key), sorted(full["rows"], key=key))

    def test_08b_a_day_with_many_documents_is_taken_in_several_calls_each_well_under_the_hosts_wait(self):
        # 本番で止まった形: 書類の多い日・1件ごとに時間がかかる。1回の呼びは、本体の待ち(30秒)よりずっと短く返す。
        day = "2026-12-04"
        Fake.state["lists"][day] = [item("S2%06d" % i, "350", "E%05d" % i, day + " 10:00") for i in range(32)]
        Fake.state["delay"] = 0.15
        peer = self.open(extra={"EDINET_TEST_BUDGET_S": "1.0", "EDINET_TEST_HARD_S": "6"})
        cursor, calls, took, cursors = None, 0, [], []
        while True:
            params = {"dataset": "archive_raw.d1", "period_from": day, "period_to": "2026-12-05"}
            if cursor:
                params["cursor"] = cursor
            began = time.monotonic()
            reply = peer.call("data.read", params)["result"]
            took.append(time.monotonic() - began)
            calls += 1
            state = json.load(open(os.path.join(self.raw, "archive-state.json"), encoding="utf-8"))
            if reply["complete"]:
                self.assertIsNone(state["partial"])
                self.assertEqual(state["reached"], day)
                break
            # 途中の日は済みにしない(reached は前の日のまま)。取れた件数が cursor に入り、呼びごとに増える。
            self.assertEqual(state["reached"], "2026-12-03")
            self.assertEqual(state["partial"]["day"], day)
            self.assertNotIn(reply["next_cursor"], cursors)
            cursors.append(reply["next_cursor"])
            cursor = reply["next_cursor"]
            self.assertLess(calls, 40)
        self.assertGreater(calls, 3)  # 1回では終わらず、分けて返した
        self.assertLess(max(took), 4.0, took)  # 時間(1秒)を少し超えても、hard(6秒)・本番の30秒には遠い
        fetched = [r["path"] for r in Fake.state["requests"] if r["path"].startswith("/api/v2/documents/")]
        self.assertEqual(len(fetched), 32)
        self.assertEqual(len(set(fetched)), 32, "取った書類を取り直した")
        # 一覧は、続きの回ごとに1回だけ引き直す(書類の数 × 回数にはならない)。
        lists = [r for r in Fake.state["requests"] if r["path"] == "/api/v2/documents.json"]
        self.assertEqual(len(lists), calls)

    def test_08c_one_slow_answer_does_not_carry_a_call_past_its_end(self):
        # 1件の応答が遅い(書類の応答が hard より長い)。呼びは hard の少し先までで、失敗として止まる(冷却あり)。待ち続けない。
        Fake.state["delay_docs"] = 5.0
        peer = self.open(extra={"EDINET_TEST_BUDGET_S": "0.5", "EDINET_TEST_HARD_S": "3"})
        began = time.monotonic()
        error = peer.call("data.read", {"dataset": "archive_raw.d1", "period_from": "2026-12-01", "period_to": "2026-12-02"})["error"]
        took = time.monotonic() - began
        self.assertEqual(error["code"], "CONNECT")
        self.assertLess(took, 6.0, took)
        state = json.load(open(os.path.join(self.raw, "archive-state.json"), encoding="utf-8"))
        self.assertEqual(state["stop"]["code"], "CONNECT")
        self.assertIsNotNone(state["stop"]["until"])  # 失敗が続く相手を、呼びごとに叩き直さない

    def test_08e_the_provider_keeps_its_own_log_of_each_call_and_it_holds_no_key(self):
        # 本体は標準エラーの末尾20行を、動いている間だけ持つ。止まった後にも、各回の始め・終わり・止めた理由が残る。
        peer = self.open(extra={"EDINET_TEST_BUDGET_S": "0"})
        first = self.read(peer)["result"]
        peer.call("data.read", {"dataset": "filings_index.d1", "cursor": first["next_cursor"], "period_to": "2026-12-03"})
        bad = self.open(secrets=True, key="WRONG-KEY-0123456789")
        self.assertEqual(bad.call("data.read", {"dataset": "archive_raw.d1", "period_from": "2026-12-01", "period_to": "2026-12-02"})["error"]["code"], "AUTH_REQUIRED")
        text = open(os.path.join(self.raw, "provider.log"), encoding="utf-8").read()
        self.assertIn("data.read filings_index.d1 period_from=2026-12-01 period_to=2026-12-03 cursor=None", text)
        self.assertIn("次=2026-12-01+1", text)  # 日の途中で返した印
        self.assertIn("data.read 失敗 AUTH_REQUIRED", text)  # 止まった理由
        for secret in (KEY, "WRONG-KEY-0123456789", "127.0.0.1", "Subscription-Key"):
            self.assertNotIn(secret, text)

    def test_08d_a_cursor_that_is_not_ours_is_refused(self):
        peer = self.open()
        for text in ("2026-12-01+x", "2026-12-01+", "x+1", "2026-13-01+1"):
            reply = peer.call("data.read", {"dataset": "archive_raw.d1", "cursor": base64.b64encode(text.encode()).decode()})
            self.assertEqual(reply["error"]["code"], "INVALID_PARAMS", text)

    # ---- 間隔・再試行・接続先 ----

    def test_09_requests_keep_the_gap(self):
        peer = self.open(extra={"EDINET_TEST_GAP_S": "0.3"})
        self.read(peer)
        times = [r["at"] for r in Fake.state["requests"]]
        self.assertGreater(len(times), 4)
        self.assertTrue(all(b - a >= 0.25 for a, b in zip(times, times[1:])), "要求の間隔が決めた幅より短い")

    def test_09b_the_gap_holds_between_two_runs_and_between_two_calls(self):
        # 取り込みをまたいでも(別のプロセス・同じプロセスの次の data.read でも)、前の要求から決めた幅をあける。
        extra = {"EDINET_TEST_GAP_S": "0.4"}
        first = self.open(extra=extra)
        self.read(first, period_to="2026-12-02")
        first.close()
        count = len(Fake.state["requests"])
        second = self.open(extra=extra)  # 別のプロセス: 前のプロセスの最後の要求の直後に始まる
        self.read(second, period_from="2026-12-02", period_to="2026-12-03")
        times = [r["at"] for r in Fake.state["requests"]]
        self.assertGreater(len(times), count)
        self.assertGreaterEqual(times[count] - times[count - 1], 0.35, "別のプロセスの最初の要求が、前の要求から幅をあけていない")
        count = len(Fake.state["requests"])
        self.read(second, period_from="2026-12-01", period_to="2026-12-02")  # 同じプロセスの次の呼び出し
        times = [r["at"] for r in Fake.state["requests"]]
        self.assertGreater(len(times), count)
        self.assertGreaterEqual(times[count] - times[count - 1], 0.35, "次の data.read の最初の要求が、前の要求から幅をあけていない")

    def test_09c_a_wrong_time_in_the_last_request_file_costs_at_most_one_gap(self):
        extra = {"EDINET_TEST_GAP_S": "0.3"}
        for content in ('{"at": %r}' % (time.time() + 3600), "garbage", '{"at": "x"}', '{"at": true}', '[]'):
            os.makedirs(self.raw, exist_ok=True)
            with open(os.path.join(self.raw, "last-request.json"), "w", encoding="utf-8") as handle:
                handle.write(content)
            started = time.monotonic()
            peer = self.open(extra=extra)
            self.assertNotIn("error", self.read(peer, period_to="2026-12-02"), content)
            self.assertLess(time.monotonic() - started, 5, content)  # 未来の時刻でも、待つのは幅1つ分まで(1時間待たない)

    def test_10_429_and_5xx_are_tried_again_up_to_three_times_then_given_up(self):
        Fake.state["fail"]["/api/v2/documents.json"] = [429, 503]
        peer = self.open()
        self.assertNotIn("error", self.read(peer, period_to="2026-12-02"))
        attempts = [json.loads(l) for l in open(os.path.join(self.raw, "attempts.jsonl"), encoding="utf-8")]
        self.assertEqual([a["status"] for a in attempts[:3]], [429, 503, 200])
        Fake.state["fail"]["/api/v2/documents.json"] = [429, 429, 429, 429]
        error = self.read(self.open(), period_from="2026-12-02", period_to="2026-12-03")["error"]
        self.assertEqual((error["code"], error["retryable"]), ("RATE_LIMITED", True))

    def test_11_the_base_url_from_the_environment_is_only_for_this_machine(self):
        sys.path.insert(0, HERE)
        try:
            import importlib
            module = importlib.import_module("provider")
            old = os.environ.get("EDINET_BASE_URL")
            os.environ["EDINET_BASE_URL"] = "https://example.invalid"
            try:
                self.assertEqual(module.Settings().base, "https://api.edinet-fsa.go.jp")
                os.environ["EDINET_BASE_URL"] = "http://127.0.0.1:9"
                self.assertEqual(module.Settings().base, "http://127.0.0.1:9")
            finally:
                if old is None:
                    os.environ.pop("EDINET_BASE_URL", None)
                else:
                    os.environ["EDINET_BASE_URL"] = old
        finally:
            sys.path.remove(HERE)

    # ---- 取れる期限・当時の情報・様式の区別(段0 に残す物) ----

    def index(self):
        return [json.loads(l) for l in open(os.path.join(self.raw, "index.jsonl"), encoding="utf-8")]

    def seen(self):
        return {r["docID"]: r for r in self.index() if r["kind"] == "seen"}

    def test_15_expiry_is_five_years_from_own_day_and_for_corrections_from_the_parent(self):
        Fake.state["lists"]["2026-12-02"][0]["parentDocID"] = "S1000001"  # 訂正 S1000005 の親は 12-01 提出の S1000001
        Fake.state["lists"]["2026-12-02"][0]["submitDateTime"] = "2026-12-02 16:00"
        self.read(self.open())
        seen = self.seen()
        self.assertEqual((seen["S1000001"]["expires_on"], seen["S1000001"]["expires_basis"]), ("2031-12-01", "own"))
        self.assertEqual((seen["S1000005"]["expires_on"], seen["S1000005"]["expires_basis"]), ("2031-12-01", "parent"),
                         "訂正の期限は訂正自身の提出日(12-02)ではなく、親の提出日から")

    def test_16_a_correction_whose_parent_is_unknown_is_treated_as_most_urgent(self):
        Fake.state["lists"]["2026-12-02"][0]["parentDocID"] = "S0000000"  # どの一覧にも・控えにも無い親
        self.read(self.open(), period_from="2026-12-02", period_to="2026-12-03")
        seen = self.seen()
        self.assertEqual((seen["S1000005"]["expires_on"], seen["S1000005"]["expires_basis"]), (None, "parent_unknown"))
        order = [r["path"].rsplit("/", 1)[1] for r in Fake.state["requests"] if r["path"].startswith("/api/v2/documents/")]
        self.assertEqual(order[0], "S1000005", "親が分からない物を先に取る")

    def test_17_documents_in_a_day_are_fetched_nearest_expiry_first(self):
        Fake.state["lists"] = {"2026-12-01": [
            item("S2000003", "360", "E00003", "2026-12-01 10:00", parent="S2000001"),  # 親は同じ日の古くない方
            item("S2000001", "350", "E00003", "2026-12-01 09:00"),
            item("S2000002", "360", "E00003", "2026-12-01 11:00", parent="S2000009"),  # 親は控えにも一覧にも無い
        ]}
        self.read(self.open(), period_to="2026-12-02")
        order = [r["path"].rsplit("/", 1)[1] for r in Fake.state["requests"] if r["path"].startswith("/api/v2/documents/")]
        self.assertEqual(order[0], "S2000002")
        self.assertEqual(sorted(order), ["S2000001", "S2000002", "S2000003"])

    def test_18_seen_on_the_day_is_kept_apart_from_fetched_later(self):
        Fake.state["lists"]["2026-12-02"] = [item("S3000001", "350", "E00004", "2026-12-02 10:00")]
        peer = self.open(extra={"EDINET_TEST_NOW": "2026-12-02T03:00:00Z"})  # 12-02 12:00 JST
        rows = {(r["entity"], r["period"]): r for r in self.read(peer)["result"]["rows"]}
        self.assertEqual(self.seen()["S3000001"]["observed"], "live")
        self.assertEqual(self.seen()["S1000001"]["observed"], "backfilled")
        self.assertEqual((rows[("E00004", "2026-12-02")]["fields"]["n_observed_live"], rows[("E00004", "2026-12-02")]["fields"]["n_backfilled"]), ("1", "0"))
        self.assertEqual(rows[("E00001", "2026-12-01")]["fields"]["n_backfilled"], "2")
        peer.close()
        self.peers.remove(peer)
        # 次の日に読み直しても、当日に見た物は backfilled に変わらない
        later = self.open(extra={"EDINET_TEST_NOW": "2026-12-05T03:00:00Z"})
        rows = {(r["entity"], r["period"]): r for r in self.read(later, period_from="2026-12-02", period_to="2026-12-03")["result"]["rows"]}
        self.assertEqual(rows[("E00004", "2026-12-02")]["fields"]["n_observed_live"], "1")

    def test_19_an_emptied_row_is_not_read_as_not_there_then(self):
        peer = self.open()
        self.read(peer)
        before = tree_bytes(self.raw)
        Fake.state["lists"]["2026-12-01"] = [
            {"docID": "S1000001", "docTypeCode": None, "submitDateTime": None, "subjectEdinetCode": None, "withdrawalStatus": "0"},
            {"docID": "S9999999", "docTypeCode": None, "submitDateTime": None, "subjectEdinetCode": None, "withdrawalStatus": "0"},
            item("S1000002", "350", "E00001", "2026-12-01 15:30"),
            item("S1000004", "350", "E00002", "2026-12-01 11:00"),
        ]
        reply = self.read(peer, period_to="2026-12-02")
        self.assertNotIn("error", reply)
        for row in reply["result"]["rows"]:
            if row["period"] == "2026-12-01":
                self.assertEqual(row["fields"]["n_unreadable_in_day"], "2", "その日の「行が無い」は当時無かった証拠にならない印")
        index = self.index()
        changes = {(r["kind"], r["docID"]): r for r in index if r["kind"] in ("state_change", "unseen_unreadable")}
        self.assertEqual(changes[("state_change", "S1000001")]["state"], "unreadable_expired_or_unknown")
        self.assertIn(("unseen_unreadable", "S9999999"), changes)
        after = tree_bytes(self.raw)
        self.assertEqual(after[os.path.join("docs", "S1000001.type1.zip")], before[os.path.join("docs", "S1000001.type1.zip")], "前に控えた書類は残る")
        self.assertEqual(len(self.seen()), 5)

    def test_20_a_withdrawn_row_is_told_apart_from_an_expired_one(self):
        peer = self.open()
        self.read(peer)
        Fake.state["lists"]["2026-12-02"][1] = {"docID": "S1000006", "docTypeCode": None, "submitDateTime": None,
                                                 "subjectEdinetCode": None, "withdrawalStatus": "2", "parentDocID": None}
        self.read(peer, period_from="2026-12-02", period_to="2026-12-03")
        states = {r["docID"]: r["state"] for r in self.index() if r["kind"] == "state_change"}
        self.assertEqual(states["S1000006"], "withdrawn")

    def test_21_the_reason_and_the_time_are_kept_for_what_could_not_be_fetched(self):
        Fake.state["expired"].add("S1000002")
        peer = self.open()
        self.read(peer)
        missing = [r for r in self.index() if r["kind"] == "doc_missing"][0]
        self.assertEqual((missing["docID"], missing["reason"]), ("S1000002", "404"))
        self.assertRegex(missing["fetched_at"], r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
        count = len(Fake.state["requests"])
        self.read(peer)  # 404 は取り直し続けない
        again = [r for r in Fake.state["requests"][count:] if r["path"].endswith("S1000002")]
        self.assertEqual(again, [])
        # 失敗(5xx)の理由も、コードだけで残る
        Fake.state["lists"]["2026-12-03"] = [item("S4000001", "350", "E00005", "2026-12-03 09:00")]
        Fake.state["fail"]["/api/v2/documents/S4000001"] = [500, 500, 500, 500]
        error = self.read(peer, period_from="2026-12-03", period_to="2026-12-04")["error"]
        self.assertEqual(error["code"], "UPSTREAM")
        failed = [r for r in self.index() if r["kind"] == "doc_failed"][0]
        self.assertEqual((failed["docID"], failed["reason"]), ("S4000001", "http_500"))
        self.assertNotIn("echo", json.dumps(failed))  # サーバーの失敗の本文(URL を写す)は残さない

    def test_22_the_form_era_is_not_decided_by_the_submission_date(self):
        Fake.state["lists"] = {"2026-05-02": [
            dict(item("S5000001", "350", "E00006", "2026-05-02 09:00"), formCode="030000", ordinanceCode="060"),
            dict(item("S5000002", "350", "E00007", "2026-05-02 10:00"), formCode="030001", ordinanceCode="060"),
        ], "2026-04-30": [item("S5000003", "350", "E00008", "2026-04-30 10:00")]}
        self.read(self.open(), period_from="2026-04-30", period_to="2026-05-03")
        seen = self.seen()
        for doc_id in ("S5000001", "S5000002", "S5000003"):
            self.assertEqual((seen[doc_id]["era"], seen[doc_id]["obligation_date"]), ("unresolved", None), doc_id)
        self.assertEqual((seen["S5000001"]["form_code"], seen["S5000002"]["form_code"]), ("030000", "030001"))
        self.assertEqual([seen[d]["submitted_on_or_after_change"] for d in ("S5000001", "S5000003")], [True, False])

    # ---- 段1 の系列が過去の時点に見えない・取れなかった日を分ける ----

    @staticmethod
    def history_usable_from(row):
        """data.md 4.23 の表の、過去分の取り込みの行の決まり: published_at があればそれ、無ければ読まない(None)。"""
        return row.get("published_at")

    def test_23_backfilled_rows_carry_no_publication_time_so_they_stay_out_of_the_past(self):
        Fake.state["lists"]["2026-12-02"] = [item("S3000001", "350", "E00004", "2026-12-02 10:00"),
                                             item("S3000002", "350", "E00005", "2026-12-02 11:00")]
        live = self.open(extra={"EDINET_TEST_NOW": "2026-12-02T03:00:00Z"})  # 12-02 12:00 JST
        rows = {(r["entity"], r["period"]): r for r in self.read(live)["result"]["rows"]}
        self.assertEqual(rows[("E00004", "2026-12-02")]["published_at"], "2026-12-02T01:00:00Z", "当日のうちに見た行は公表時刻を持つ")
        self.assertIsNone(self.history_usable_from(rows[("E00001", "2026-12-01")]), "後から取った行は過去分として読まれない")
        # 当日に見た書類と後から取った書類が同じ行に混ざる時も、公表時刻は付けない
        Fake.state["lists"]["2026-12-02"].append(item("S3000003", "350", "E00004", "2026-12-02 15:00"))
        later = self.open(extra={"EDINET_TEST_NOW": "2026-12-03T03:00:00Z"})
        rows = {(r["entity"], r["period"]): r for r in self.read(later, period_from="2026-12-02", period_to="2026-12-03")["result"]["rows"]}
        mixed = rows[("E00004", "2026-12-02")]
        self.assertEqual((mixed["fields"]["n_observed_live"], mixed["fields"]["n_backfilled"]), ("1", "1"))
        self.assertIsNone(self.history_usable_from(mixed))
        self.assertEqual(self.history_usable_from(rows[("E00005", "2026-12-02")]), "2026-12-02T02:00:00Z")

    def test_24_a_day_with_no_company_rows_is_told_from_a_day_with_nothing_by_the_coverage_series(self):
        Fake.state["lists"]["2026-12-03"] = []  # 一覧が空の日(本当に対象なし)
        Fake.state["lists"]["2026-12-04"] = [  # 全部の行が期限切れ・取下げで空
            {"docID": "S6000001", "docTypeCode": None, "submitDateTime": None, "subjectEdinetCode": None, "withdrawalStatus": "0"},
            {"docID": "S6000002", "docTypeCode": None, "submitDateTime": None, "subjectEdinetCode": None, "withdrawalStatus": "2"}]
        Fake.state["lists"]["2026-12-05"] = [item("S6000003", "120", "E00009", "2026-12-05 09:00")]  # 有報だけ
        peer = self.open()
        args = {"period_from": "2026-12-03", "period_to": "2026-12-06"}
        self.assertEqual(self.read(peer, **args)["result"]["rows"], [], "3日とも会社の行は0")
        coverage = {r["period"]: r for r in self.read(peer, dataset="list_coverage.d1", **args)["result"]["rows"]}
        self.assertEqual({d: tuple(r["fields"][k] for k in ("n_items", "n_targets", "n_unreadable")) for d, r in coverage.items()},
                         {"2026-12-03": ("0", "0", "0"), "2026-12-04": ("2", "0", "2"), "2026-12-05": ("1", "0", "0")})
        for row in coverage.values():
            self.assertEqual(row["entity"], "*")
            self.assertRegex(row["published_at"], r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
            self.assertEqual(row["published_at"][:10], time.strftime("%Y-%m-%d", time.gmtime()), "公表時刻は一覧を取った時刻(その日の出来事の時刻ではない)")
        spec = peer.call("spec")["result"]["data"]["datasets"]
        self.assertEqual({d["id"]: d["publication"]["stamped"] for d in spec if d["id"] != "archive_raw.d1"}, {"filings_index.d1": True, "list_coverage.d1": True})

    def test_25_the_company_rows_do_not_depend_on_withdrawal_flags_read_later(self):
        first = self.open()
        before = {(r["entity"], r["period"]): r["fields"] for r in self.read(first)["result"]["rows"]}
        Fake.state["lists"]["2026-12-01"][0]["withdrawalStatus"] = "2"
        after = {(r["entity"], r["period"]): r["fields"] for r in self.read(first)["result"]["rows"]}
        self.assertEqual(before, after)

    def test_26_today_is_read_again_next_time_so_a_late_filing_of_the_day_is_not_missed(self):
        Fake.state["lists"] = {"2026-12-02": [item("S7000001", "350", "E00010", "2026-12-02 10:00")]}
        morning = self.open(extra={"EDINET_TEST_NOW": "2026-12-02T03:00:00Z"})  # 12-02 12:00 JST
        first = self.read(morning, period_from="2026-12-02", period_to="2026-12-10")["result"]
        self.assertTrue(first["complete"])
        self.assertEqual(base64.b64decode(first["next_cursor"]).decode(), "2026-12-01", "続きは昨日から")
        morning.close()
        self.peers.remove(morning)
        Fake.state["lists"]["2026-12-02"].append(item("S7000002", "350", "E00010", "2026-12-02 16:30"))
        evening = self.open(extra={"EDINET_TEST_NOW": "2026-12-02T09:00:00Z"})  # 12-02 18:00 JST
        again = evening.call("data.read", {"dataset": "filings_index.d1", "cursor": first["next_cursor"], "period_to": "2026-12-10"})["result"]
        row = [r for r in again["rows"] if r["entity"] == "E00010"][0]
        self.assertEqual((row["fields"]["n_reports"], row["fields"]["n_observed_live"]), ("2", "2"))
        self.assertEqual(self.seen()["S7000002"]["observed"], "live")

    # ---- キーも URL も、どこにも書かれない ----

    def assert_nothing_leaks(self, peer):
        everything = {"stderr": peer.stderr, "replies": "".join(peer.replies)}
        for name, data in tree_bytes(self.raw).items():
            if name.endswith(".zip") or name.startswith("lists"):
                continue  # 取得した書類・一覧そのもの(合成。キーを含まない)
            everything[name] = data.decode("utf-8")
        for where, text in everything.items():
            self.assertNotIn(KEY, text, where)
            self.assertNotIn("Subscription-Key", text.replace("Subscription-Key=***", ""), where)
            self.assertNotIn("127.0.0.1", text, where)
            self.assertNotIn("/api/v2/documents.json?", text, where)

    def test_12_the_key_is_not_written_anywhere_when_all_goes_well(self):
        peer = self.open()
        self.read(peer)
        peer.close()
        self.peers.remove(peer)
        self.assert_nothing_leaks(peer)
        self.assertTrue(any(KEY in "".join(str(v) for v in r["query"]["Subscription-Key"]) for r in Fake.state["requests"]),
                        "(確認)要求にはキーが付いている")

    def test_13_the_key_is_not_written_when_things_fail(self):
        for fail, code in (([429, 429, 429, 429], "RATE_LIMITED"), (["drop", "drop", "drop", "drop"], "CONNECT"), ([500, 500, 500, 500], "UPSTREAM")):
            with self.subTest(code=code):
                Fake.state["fail"]["/api/v2/documents.json"] = list(fail)
                peer = Peer(self.url, self.raw)
                reply = self.read(peer, period_to="2026-12-02")
                self.assertEqual(reply["error"]["code"], code)
                peer.close()
                self.assert_nothing_leaks(peer)

    def test_14_a_wrong_key_asks_a_person_and_the_server_echo_is_not_repeated(self):
        peer = Peer(self.url, self.raw)
        peer.proc.stdin.close()
        peer.proc.wait(timeout=10)
        bad = Peer.__new__(Peer)
        env = dict(os.environ, EDINET_BASE_URL=self.url, EDINET_RAW_DIR=self.raw, EDINET_TEST_GAP_S="0")
        bad.proc = subprocess.Popen([sys.executable, "-I", PROVIDER], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, env=env, encoding="utf-8")
        bad.serial, bad.replies = 0, []
        bad.call("hello", {"protocol": {"min": "0.1", "max": "0.2"}, "secrets": {"subscription_key": "SYNTHKEY-wrong"}})
        reply = self.read(bad)
        self.assertEqual((reply["error"]["code"], reply["error"]["needs_human"]), ("AUTH_REQUIRED", True))
        bad.close()
        for text in (bad.stderr, "".join(bad.replies)):
            self.assertNotIn("SYNTHKEY-wrong", text)
            self.assertNotIn("Access denied", text)
            self.assertNotIn("127.0.0.1", text)

    # ---- 控えだけを取る dataset(archive_raw.d1): 本番の Mac で段0 だけを始めるための守り ----

    ARCHIVE_DAYS = {"period_from": "2026-12-01", "period_to": "2026-12-03"}

    def archive(self, peer, **params):
        return peer.call("data.read", dict({"dataset": "archive_raw.d1"}, **dict(self.ARCHIVE_DAYS, **params)))

    def limits(self, **values):
        os.makedirs(self.raw, exist_ok=True)
        with open(os.path.join(self.raw, "archive-limits.json"), "w", encoding="utf-8") as handle:
            json.dump(values, handle)

    def state(self):
        with open(os.path.join(self.raw, "archive-state.json"), encoding="utf-8") as handle:
            return json.load(handle)

    def test_27_the_archive_dataset_keeps_the_raw_files_and_returns_no_rows(self):
        peer = self.open()
        result = self.archive(peer)["result"]
        self.assertEqual((result["rows"], result["complete"]), ([], True))
        docs = sorted(n for n in tree_bytes(self.raw) if n.startswith("docs"))
        self.assertEqual(len(docs), 5)
        self.assertEqual(len([n for n in tree_bytes(self.raw) if n.startswith("lists")]), 2)
        self.assertEqual(self.state()["reached"], "2026-12-02")
        self.assertIsNone(self.state()["stop"])
        # 同じ期間の2つの dataset の行は、いつもどおり返る(控えの dataset は、それらの続きに触れない)。
        self.assertTrue(self.read(peer)["result"]["rows"])

    def test_28_it_writes_nowhere_but_the_raw_folder(self):
        outside = os.path.join(self.tmp.name, "elsewhere")
        os.makedirs(outside)
        before = set(os.listdir(self.tmp.name))
        self.archive(self.open())
        self.assertEqual(set(os.listdir(self.tmp.name)) - before, {os.path.basename(self.raw)})  # raw/ のほかに何も増えない
        self.assertEqual(os.listdir(outside), [])
        self.assertEqual(sorted(n for n in os.listdir(self.raw) if not n.startswith(".")),
                         ["archive-state.json", "attempts.jsonl", "docs", "index.jsonl", "last-request.json", "lists", "provider.log"])

    def test_29_requests_keep_one_second_in_the_real_setting_whatever_the_environment_says(self):
        code = ("import os,sys;sys.path.insert(0,%r);os.environ['EDINET_TEST_GAP_S']='0';os.environ['EDINET_BASE_URL']='https://example.invalid';"
                "import provider;s=provider.Settings();print(s.gap_s, s.base, s.test_mode)" % HERE)
        out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=True).stdout.split()
        self.assertEqual(out, ["1.0", "https://api.edinet-fsa.go.jp", "False"])

    def test_30_the_limits_file_is_read_strictly(self):
        sys.path.insert(0, HERE)
        try:
            import importlib
            module = importlib.import_module("provider")
        finally:
            sys.path.remove(HERE)
        store = module.RawStore(self.raw)
        os.makedirs(self.raw, exist_ok=True)
        path = os.path.join(self.raw, "archive-limits.json")
        self.assertEqual(module.read_limits(store, False), (3000, 20.0), "無ければ既定")
        for text in ("{not json", "[]", json.dumps({"max_requests_per_day": 0, "min_free_gb": 1}),
                     json.dumps({"max_requests_per_day": 20001, "min_free_gb": "20"}),
                     json.dumps({"max_requests_per_day": True, "min_free_gb": True}),
                     json.dumps({"max_requests_per_day": 1.5})):
            with open(path, "w") as handle:
                handle.write(text)
            self.assertEqual(module.read_limits(store, False), (3000, 20.0), text)
        with open(path, "w") as handle:
            handle.write(json.dumps({"max_requests_per_day": 15000, "min_free_gb": 30}))
        self.assertEqual(module.read_limits(store, False), (15000, 30.0))
        with open(path, "w") as handle:
            handle.write(json.dumps({"max_requests_per_day": 20000, "min_free_gb": 5}))
        self.assertEqual(module.read_limits(store, False), (20000, 5.0), "上限・下限の端は通る")

    def test_31_the_day_s_requests_are_capped_and_the_cap_counts_the_retries_and_survives_a_restart(self):
        self.limits(max_requests_per_day=3)
        peer = self.open()
        error = self.archive(peer)["error"]
        self.assertEqual(error["code"], "ARCHIVE_LIMIT")
        self.assertIn("period_from=2026-12-01", error["message"])  # どこから続けるかを言う
        self.assertEqual(len(Fake.state["requests"]), 3, "上限のちょうどで止まる")
        self.assertEqual(self.state()["stop"]["code"], "ARCHIVE_LIMIT")
        # 同じ日にもう一度: 要求を1つも出さない。プロセスを起動し直しても数は記録から読む。
        peer.close()
        self.peers.remove(peer)
        again = self.open()
        self.assertEqual(self.archive(again)["error"]["code"], "ARCHIVE_LIMIT")
        self.assertEqual(len(Fake.state["requests"]), 3)
        # 上限を上げれば、控えた書類は取り直さずに続きから進む。
        self.limits(max_requests_per_day=100)
        done = self.archive(again)
        self.assertNotIn("error", done)
        kept = [r["path"] for r in Fake.state["requests"] if r["path"].startswith("/api/v2/documents/")]
        self.assertEqual(len(kept), len(set(kept)), "同じ書類を2度取らない")
        self.assertEqual(len([n for n in tree_bytes(self.raw) if n.startswith("docs")]), 5)

    def test_32_a_free_space_below_the_floor_stops_before_any_request(self):
        self.limits(min_free_gb=10 ** 9)  # 試験の置き場の空きが、決して足りない下限
        error = self.archive(self.open())["error"]
        self.assertEqual((error["code"], error["needs_human"]), ("DISK_LOW", True))
        self.assertEqual(Fake.state["requests"], [])
        self.assertEqual([n for n in tree_bytes(self.raw) if n.startswith(("docs", "lists"))], [])

    def test_33_429_5xx_and_a_dead_connection_stop_the_archive_and_it_stays_stopped_for_a_while(self):
        for fail, code in (([429] * 4, "RATE_LIMITED"), ([503] * 4, "UPSTREAM"), (["drop"] * 4, "CONNECT")):
            with self.subTest(code=code):
                Fake.state["requests"].clear()
                Fake.state["fail"]["/api/v2/documents.json"] = list(fail)
                if os.path.exists(os.path.join(self.raw, "archive-state.json")):
                    os.remove(os.path.join(self.raw, "archive-state.json"))
                peer = Peer(self.url, self.raw)
                self.assertEqual(self.archive(peer)["error"]["code"], code)
                self.assertEqual(len(Fake.state["requests"]), 4, "最初の1回と、再試行3回で止まる")
                stop = self.state()["stop"]
                self.assertEqual(stop["code"], code)
                self.assertIsNotNone(stop["until"])
                # 時間が過ぎるまで、要求を出さない。
                Fake.state["fail"]["/api/v2/documents.json"] = []
                self.assertEqual(self.archive(peer)["error"]["code"], "ARCHIVE_COOLDOWN")
                self.assertEqual(len(Fake.state["requests"]), 4)
                peer.close()
                # 時間が過ぎれば(別の時計で起動)、同じ命令で進む。
                later = Peer(self.url, self.raw, extra={"EDINET_TEST_NOW": "2099-01-01T00:00:00Z"})
                self.assertNotIn("error", self.archive(later))
                self.assertIsNone(self.state()["stop"])
                later.close()

    def test_34_a_wrong_key_stops_after_one_request_and_waits_for_a_person(self):
        peer = Peer(self.url, self.raw, key="SYNTHKEY-wrong")
        error = self.archive(peer)["error"]
        self.assertEqual((error["code"], error["needs_human"]), ("AUTH_REQUIRED", True))
        self.assertEqual(len(Fake.state["requests"]), 1)
        self.assertEqual(self.archive(peer)["error"]["code"], "ARCHIVE_COOLDOWN")
        self.assertEqual(len(Fake.state["requests"]), 1)
        until = self.state()["stop"]["until"]
        self.assertTrue(until)
        peer.close()
        for text in (peer.stderr, "".join(peer.replies), json.dumps(self.state())):
            self.assertNotIn("SYNTHKEY-wrong", text)
            self.assertNotIn("Access denied", text)

    def test_35_the_key_is_in_no_output_log_index_state_or_error_of_the_archive(self):
        for fail in ([], [429] * 4, ["drop"] * 4, [500] * 4):
            Fake.state["fail"]["/api/v2/documents.json"] = list(fail)
            state_file = os.path.join(self.raw, "archive-state.json")
            if os.path.exists(state_file):
                os.remove(state_file)
            peer = Peer(self.url, self.raw)
            self.archive(peer)
            peer.close()
            self.assert_nothing_leaks(peer)
            for name in ("archive-state.json", "attempts.jsonl", "index.jsonl"):
                self.assertNotIn(KEY, open(os.path.join(self.raw, name), encoding="utf-8").read(), name)

    def test_36_stopping_in_the_middle_leaves_no_broken_document_and_the_same_command_goes_on(self):
        Fake.state["delay"] = 0.15
        peer = Peer(self.url, self.raw)
        peer.proc.stdin.write(json.dumps({"id": 99, "method": "data.read", "params": dict({"dataset": "archive_raw.d1"}, **self.ARCHIVE_DAYS)}) + "\n")
        peer.proc.stdin.flush()
        deadline = time.monotonic() + 10
        while len([r for r in Fake.state["requests"] if r["path"].startswith("/api/v2/documents/")]) < 2 and time.monotonic() < deadline:
            time.sleep(0.02)
        peer.proc.kill()  # いきなり止める
        peer.proc.wait(timeout=10)
        if peer in self.peers:
            self.peers.remove(peer)
        for name, data in tree_bytes(self.raw).items():
            if name.startswith("docs") and name.endswith(".zip"):
                self.assertEqual(data, b"PK-synthetic-zip-" + os.path.basename(name).split(".")[0].encode(), name)
        # 止まった時に、書きかけの書類と切れた索引の行が残っていても。
        os.makedirs(os.path.join(self.raw, "docs"), exist_ok=True)
        with open(os.path.join(self.raw, "docs", "S1000009.type1.zip.part"), "wb") as handle:
            handle.write(b"half")
        with open(os.path.join(self.raw, "index.jsonl"), "a", encoding="utf-8") as handle:
            handle.write('{"kind": "doc", "docI')  # 改行なしで切れた最後の行
        Fake.state["delay"] = 0
        kept_before = {n.split("/")[-1].split(".")[0] for n in tree_bytes(self.raw) if n.startswith("docs") and n.endswith(".zip")}
        self.assertTrue(kept_before, "止める前に少なくとも1件は控えられている")
        before = len(Fake.state["requests"])
        again = self.open()
        result = self.archive(again)["result"]
        self.assertTrue(result["complete"])
        names = tree_bytes(self.raw)
        self.assertFalse([n for n in names if n.endswith(".part")], "書きかけは消える")
        self.assertEqual(len([n for n in names if n.startswith("docs") and n.endswith(".zip")]), 5)
        index = [json.loads(l) for l in open(os.path.join(self.raw, "index.jsonl"), encoding="utf-8") if l.strip() and l.strip().startswith("{") and l.strip().endswith("}")]
        self.assertTrue(index)
        taken = [r["path"].rsplit("/", 1)[-1] for r in Fake.state["requests"][before:] if r["path"].startswith("/api/v2/documents/") and r["path"] != "/api/v2/documents.json"]
        self.assertFalse(kept_before & set(taken), "控えのある書類は取り直さない")
        self.assertEqual(len(taken), len(set(taken)))

    def test_37_a_document_kept_before_its_index_line_was_written_gets_a_line_when_found(self):
        peer = self.open()
        self.archive(peer)
        peer.close()
        self.peers.remove(peer)
        path = os.path.join(self.raw, "index.jsonl")
        rows = [json.loads(l) for l in open(path, encoding="utf-8")]
        lost = [r for r in rows if r["kind"] == "doc" and r["docID"] == "S1000001"][0]
        with open(path, "w", encoding="utf-8") as handle:
            for r in rows:
                if r is not lost:
                    handle.write(json.dumps(r, sort_keys=True) + "\n")
        again = self.open()
        self.archive(again)
        found = [json.loads(l) for l in open(path, encoding="utf-8") if '"recovered"' in l]
        self.assertEqual([(r["docID"], r["sha256"]) for r in found], [("S1000001", lost["sha256"])])

    def test_38_two_runs_do_not_write_the_raw_folder_at_once(self):
        Fake.state["delay"] = 0.3
        first = Peer(self.url, self.raw)
        second = Peer(self.url, self.raw)
        self.peers.extend([first, second])
        first.proc.stdin.write(json.dumps({"id": 50, "method": "data.read", "params": dict({"dataset": "archive_raw.d1"}, **self.ARCHIVE_DAYS)}) + "\n")
        first.proc.stdin.flush()
        deadline = time.monotonic() + 10
        while not Fake.state["requests"] and time.monotonic() < deadline:
            time.sleep(0.02)
        busy = self.archive(second)["error"]
        self.assertEqual((busy["code"], busy["retryable"]), ("BUSY", True))
        self.assertEqual(json.loads(first.proc.stdout.readline())["id"], 50)  # 最初の回は最後まで進む
        Fake.state["delay"] = 0
        self.assertNotIn("error", self.archive(second))  # 終われば、次が書ける

    def test_39_the_requests_of_the_day_are_counted_in_japan_time(self):
        sys.path.insert(0, HERE)
        try:
            import importlib
            module = importlib.import_module("provider")
        finally:
            sys.path.remove(HERE)
        os.makedirs(self.raw, exist_ok=True)
        with open(os.path.join(self.raw, "attempts.jsonl"), "w", encoding="utf-8") as handle:
            for at in ("2026-12-01T14:59:59Z", "2026-12-01T15:00:00Z", "2026-12-02T14:59:59Z", "2026-12-02T15:00:00Z"):
                handle.write(json.dumps({"at": at, "path": "/x", "attempt": 0, "status": 200, "why": "ok"}) + "\n")
            handle.write('{"at": "2026-12-02T0')  # 切れた最後の行
        store = module.RawStore(self.raw)
        self.assertEqual(store.count_requests("2026-12-02"), 2)  # 日本時間の12-02 = UTC の 12-01 15:00 から 12-02 14:59:59
        self.assertEqual(store.count_requests("2026-12-01"), 1)
        store.record("attempts.jsonl", {"at": "2026-12-02T01:00:00Z", "path": "/y", "attempt": 0, "status": 200, "why": "ok"})
        self.assertEqual(store.count_requests("2026-12-02"), 3, "切れた行の後に、行を改めて足す")

    def test_40_a_long_range_goes_on_by_the_cursor_and_ends_complete(self):
        peer = self.open()
        params = {"period_from": "2026-10-01", "period_to": "2026-12-03"}
        calls, result = 0, {"complete": False}
        while not result["complete"] and calls < 6:
            result = self.archive(peer, **params)["result"] if calls == 0 else self.archive(peer, cursor=result["next_cursor"], **params)["result"]
            calls += 1
            self.assertEqual(result["rows"], [])
        self.assertEqual((result["complete"], calls), (True, 3), "63 日は 31 日ずつ")
        self.assertEqual(self.state()["reached"], "2026-12-02")


if __name__ == "__main__":
    unittest.main(testRunner=unittest.TextTestRunner(stream=sys.stdout, verbosity=1))
