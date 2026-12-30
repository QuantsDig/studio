#!/usr/bin/env python3
"""conformance.py が、本体につながる提供元を落とさず、つながらない・規格に外れた提供元を落とすことの試験。

提供元の代わりの小さな相手(下の `serve`)を子プロセスとして起動し、conformance.py の検査の関数と
`main` を直接呼ぶ。相手は4通り + 1: 0.1 だけ・0.2 だけ・本体の範囲と重ならない・データだけ(口座も注文も無い)・
注文を宣言するのに `rules` が無い。本体の版の範囲との2か所のずれは、`crates/qrp-cli/tests/kit_tools.rs` が見る。
キット(scripts/provider-kit.mjs)には入れない(キットの利用者の物ではなく、検査器そのものの試験)。

    python3 examples/provider-mock/conformance_peers_test.py
"""

import io
import json
import os
import sys
import unittest
import warnings
from contextlib import redirect_stderr, redirect_stdout
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import conformance  # noqa: E402

# conformance.py の相手の標準入出力は、検査の終わりまで開いている(検査器の側の既知の作り)。警告は試験の読み物にしない。
warnings.simplefilter("ignore", ResourceWarning)


def version(text):
    major, minor = text.split(".")
    return (int(major), int(minor))


def serve(low, high, kind):
    """相手の本体: hello・spec・ping だけに答える。範囲は low〜high、kind は spec の中身を決める。"""
    if kind.startswith("stderr="):  # 標準エラーに1行書いて始まる相手(偽の値だけを使う)
        sys.stderr.write(kind[len("stderr="):] + "\n")
        sys.stderr.flush()
    for line in sys.stdin:
        request = json.loads(line)
        method, params = request["method"], request.get("params") or {}
        out = {"id": request["id"]}
        if method == "hello" and kind in ("echo-secret", "echo-secret-part", "quiet-secret"):
            # 渡された鍵の扱い: そのまま・先頭6文字だけを標準エラーに書く相手と、受けても書かない相手(作り物の値だけ)。
            for value in (params.get("secrets") or {}).values():
                if kind == "echo-secret":
                    sys.stderr.write("connecting with " + value + "\n")
                elif kind == "echo-secret-part":
                    sys.stderr.write("trace " + value[:6] + " done\n")
            sys.stderr.flush()
        if method == "hello":
            asked = params["protocol"]
            common = min(version(asked["max"]), version(high))
            if common < max(version(asked["min"]), version(low)):
                out["error"] = {"code": "PROTOCOL_MISMATCH", "message": "版が合わない", "retryable": False,
                                "needs_human": False, "detail": {"provider": {"min": low, "max": high}}}
            else:
                out["result"] = {"protocol": "%d.%d" % common, "provider": {"name": "peer", "version": "1"},
                                 "epoch": "e1", "now": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")}
        elif method == "spec":
            spec = {"provider": {"name": "peer", "version": "1"}, "protocol": {"min": low, "max": high},
                    "kind": "external", "execution": "API", "features": {}}
            if kind == "data":
                spec["data"] = {"access": "GRANTED", "datasets": [{
                    "id": "peer.d1", "shape": "series", "entity": {"kind": "market"}, "period": {"kind": "date"},
                    "fields": [{"name": "level", "type": "decimal"}]}]}
            if kind == "orders-without-rules":
                spec["features"] = {"orders.place": {"order_types": [
                    {"kind": "MARKET", "session": "OPEN", "valid": ["DAY"]}], "idempotency": "client_id"}}
            out["result"] = spec
        elif method == "ping":
            out["result"] = {"at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")}
        else:
            out["error"] = {"code": "METHOD_NOT_FOUND", "message": "知らないメソッド: " + method,
                            "retryable": False, "needs_human": False}
        sys.stdout.write(json.dumps(out) + "\n")
        sys.stdout.flush()


def peer(low, high, kind="plain"):
    return [sys.executable, "-B", os.path.abspath(__file__), "--peer", low, high, kind]


class Hello(unittest.TestCase):
    def test_a_peer_that_speaks_only_0_1_passes(self):
        conformance.check_hello(peer("0.1", "0.1"), False)

    def test_a_peer_that_speaks_only_0_2_passes(self):
        # 本体は 0.1〜0.2 でつなぐ。検査が 0.1 だけを送っていた時は、ここで落ちた。
        conformance.check_hello(peer("0.2", "0.2"), False)

    def test_a_peer_that_speaks_0_1_to_0_2_gets_the_common_maximum(self):
        conformance.check_hello(peer("0.1", "0.2"), False)

    def test_a_peer_whose_range_does_not_overlap_ours_fails_with_the_refusal_shown(self):
        # 本体もつなげない(PROTOCOL_MISMATCH)ので、落ちるのが正しい。落ち方は読める文で、KeyError ではない。
        with self.assertRaises(AssertionError) as why:
            conformance.check_hello(peer("0.3", "0.4"), False)
        self.assertIn("hello が失敗", str(why.exception))
        self.assertIn("PROTOCOL_MISMATCH", str(why.exception))

    def test_a_refusal_without_the_range_is_still_caught(self):
        # 重ならない範囲を explicit に断る時は、話せる範囲を detail.provider に返す(provider.md §2.2)。
        # 断りに detail が無い相手は、規格に外れるので落ちる。
        broken = [sys.executable, "-B", "-c", (
            "import json,sys\n"
            "for l in sys.stdin:\n"
            " r=json.loads(l)\n"
            " if r['method']=='hello' and r['params']['protocol']['min']=='9.0':\n"
            "  print(json.dumps({'id':r['id'],'error':{'code':'PROTOCOL_MISMATCH','message':'x','retryable':False,'needs_human':False}}))\n"
            " elif r['method']=='hello':\n"
            "  print(json.dumps({'id':r['id'],'result':{'protocol':'0.2','provider':{'name':'p','version':'1'},'epoch':'e'}}))\n"
            " else:\n"
            "  print(json.dumps({'id':r['id'],'result':{'protocol':{'min':'0.2','max':'0.2'}}}))\n"
            " sys.stdout.flush()\n")]
        with self.assertRaises(AssertionError) as why:
            conformance.check_hello(broken, False)
        self.assertIn("detail.provider", str(why.exception))


class StandardError(unittest.TestCase):
    """標準エラーに鍵が混ざりうる行(偽の値だけ)を、検査が落とし、落とす文に行の中身を出さないこと。"""

    SECRET_LINES = [
        "api key = FAKE-API-KEY-VALUE-1",
        "Authorization: Bearer FAKEBEARER0123456789",
        "Cookie: sid=FAKECOOKIE-abcdef",
        "GET https://fakeuser:fakepass-xyz@example.invalid/data",
        "GET https://fakeuser123@example.invalid/data",
        "password=FAKEPASSWORD",
        "x-api-key: FAKEHEADERVALUE",
    ]
    PLAIN_LINES = [
        "FileNotFoundError: [Errno 2] No such file or directory: 'missing.csv'",
        "the key 'entity' is missing in row 3",
        "a monkey and a keyboard, key pressed",
        "GET https://example.invalid/data?mail=someone@example.invalid",
        "contact someone@example.invalid about the session",
        # 値の無い普通の文(語はあるが、後に値らしい並びが続かない)
        "authorization failed (401)",
        "cookie expired",
        "token expired, refreshing",
        "invalid api key",
        "password incorrect",
        "missing credential in request",
        "the secret is not set",
        "no token given",
    ]

    def test_each_form_that_may_hold_a_key_is_caught_without_showing_the_line(self):
        for line in self.SECRET_LINES:
            with self.assertRaises(AssertionError, msg=line) as why:
                conformance.check_process(peer("0.1", "0.2", "stderr=" + line), False)
            text = str(why.exception)
            self.assertIn("秘密らしい行がある(1 行", text)
            self.assertNotIn("fake", text.lower(), "the line is not echoed: " + line)

    def test_an_ordinary_line_is_not_taken_for_a_key(self):
        for line in self.PLAIN_LINES:
            conformance.check_process(peer("0.1", "0.2", "stderr=" + line), False)

    def test_a_word_alone_is_not_a_key_but_a_value_after_it_is(self):
        # 語の後に値らしい並びが続く時だけ。代入の形(: =)は8文字以上、空白だけの形は数字・大文字・記号を含むか20文字以上。
        for line in ("token expired, token abc123def456", "bearer eyJhbGciOiJIUzI1.e30.a", "api_key=sk_live_0123456789abcdef", '"api key": "0123456789abcdef0123"'):
            self.assertTrue(conformance.SECRET_WORDS.search(line), line)
        for line in ("token expired", "token is expired", "bearer is missing", "cookie: none", "password: ok"):
            self.assertFalse(conformance.SECRET_WORDS.search(line), line)
        # 限り(見逃す): 空白だけの形で、英小文字だけの値。
        self.assertFalse(conformance.SECRET_WORDS.search("token abcdefghij"))

    def test_pit_check_hides_the_same_lines_and_pieces_of_a_passed_value(self):
        import importlib.util
        path = os.path.join(os.path.dirname(HERE), "provider-series", "pit_check.py")
        spec = importlib.util.spec_from_file_location("pit_check_under_test", path)
        pit = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(pit)
        # The two tools hold the same pattern (they are written twice, as each is a single file).
        self.assertEqual(pit.SECRET_WORDS.pattern, conformance.SECRET_WORDS.pattern)
        for line in self.SECRET_LINES:
            self.assertTrue(pit.SECRET_WORDS.search(line), line)
        for line in self.PLAIN_LINES:
            self.assertFalse(pit.SECRET_WORDS.search(line), line)
        # A value passed in the environment: the whole value, and for a key-like long value its first and last 6 characters.
        env = {"PATH": "/usr/bin", "KEY_A": "fakeKEY-0123456789-end", "SHORT": "abc", "A_PATH": "/home/fake/some/long/path", "TEXT": "fake long text value"}
        pieces = pit.secret_pieces(env)
        self.assertIn("fakeKEY-0123456789-end", pieces)
        self.assertIn("fakeKE", pieces)
        self.assertIn("89-end", pieces)
        self.assertIn("abc", pieces)
        self.assertNotIn("/usr/bin", pieces)
        # A path or a text with spaces is hidden as a whole only, not by its pieces (they are in ordinary lines).
        self.assertIn("/home/fake/some/long/path", pieces)
        self.assertNotIn("/home/", pieces)
        self.assertNotIn("fake l", pieces)


TEMPLATE = os.path.join(os.path.dirname(HERE), "provider-template")


class DeclarationBeside(unittest.TestCase):
    """provider.json が起動する物の隣にある時は、その name・version と、プロバイダが名乗る物が合うことを見る。"""

    def run_in(self, edit=None, keep_declaration=True):
        import shutil
        import tempfile
        with tempfile.TemporaryDirectory() as folder:
            shutil.copy(os.path.join(TEMPLATE, "provider.py"), folder)
            if keep_declaration:
                with open(os.path.join(TEMPLATE, "provider.json"), encoding="utf-8") as handle:
                    declared = json.load(handle)
                if edit:
                    edit(declared)
                with open(os.path.join(folder, "provider.json"), "w", encoding="utf-8") as handle:
                    json.dump(declared, handle)
            out = io.StringIO()
            with redirect_stdout(out):
                code = conformance.main(["conformance.py", "--readonly", "--", sys.executable, "-B", os.path.join(folder, "provider.py")])
            return code, out.getvalue()

    def test_a_declaration_that_agrees_passes(self):
        code, text = self.run_in()
        self.assertEqual(code, 0, text)

    def test_no_declaration_beside_is_not_looked_at(self):
        code, text = self.run_in(keep_declaration=False)
        self.assertEqual(code, 0, text)

    def test_a_different_name_fails_and_says_which(self):
        code, text = self.run_in(lambda declared: declared.update(name="other-provider"))
        self.assertEqual(code, 1, text)
        self.assertIn("FAIL  1 hello", text)
        self.assertIn("隣の provider.json の name('other-provider')と、hello で名乗る name('my-provider')が違う", text)

    def test_a_different_version_fails_and_says_which(self):
        code, text = self.run_in(lambda declared: declared.update(version="0.2.0"))
        self.assertEqual(code, 1, text)
        self.assertIn("隣の provider.json の version('0.2.0')", text)

    def test_the_failure_is_in_english_when_asked(self):
        import shutil
        import tempfile
        with tempfile.TemporaryDirectory() as folder:
            shutil.copy(os.path.join(TEMPLATE, "provider.py"), folder)
            with open(os.path.join(folder, "provider.json"), "w", encoding="utf-8") as handle:
                json.dump({"name": "other-provider", "version": "0.1.0"}, handle)
            out = io.StringIO()
            with redirect_stdout(out):
                code = conformance.main(["conformance.py", "--lang", "en", "--readonly", "--", sys.executable, "-B", os.path.join(folder, "provider.py")])
            conformance._TR = None  # 後の試験に英語の設定を残さない
        self.assertEqual(code, 1, out.getvalue())
        self.assertIn("name of the provider.json next to the command ('other-provider') differs", out.getvalue())


class Help(unittest.TestCase):
    def test_help_is_not_read_as_the_command_to_start(self):
        for args, marker in ((["--help"], "適合検査の実行器"), (["-h"], "適合検査の実行器"), (["--lang", "en", "--help"], "The runner of the conformance check")):
            out = io.StringIO()
            with redirect_stdout(out):
                code = conformance.main(["conformance.py"] + args)
            conformance._TR = None
            self.assertEqual(code, 0, args)
            self.assertIn(marker, out.getvalue())
            self.assertIn("--help", out.getvalue())
            self.assertNotIn("Traceback", out.getvalue())

    def test_an_unknown_option_prints_the_usage_and_stops_without_a_traceback(self):
        for args, reason, doc in ((["--bogus"], "知らないオプション: --bogus", "適合検査の実行器"),
                                  (["--lang", "en", "--bogus"], "unknown option: --bogus", "The runner of the conformance check"),
                                  (["--readonly", "--bogus", "--", "x"], "知らないオプション: --bogus", "適合検査の実行器"),
                                  (["--lang"], "--lang には値", "適合検査の実行器")):
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                code = conformance.main(["conformance.py"] + args)
            conformance._TR = None
            self.assertEqual(code, 2, args)
            self.assertIn(reason, err.getvalue())
            self.assertIn(doc, err.getvalue())
            self.assertNotIn("Traceback", err.getvalue() + out.getvalue())
            self.assertEqual(out.getvalue(), "", "usage of a mistake goes to stderr, nothing is run")

    def test_the_command_after_the_double_dash_is_still_a_command(self):
        # `--` の後ろの `--help` は、検査される側の引数であって、使い方の要求ではない。
        out = io.StringIO()
        with redirect_stdout(out):
            with self.assertRaises(Exception):
                conformance.main(["conformance.py", "--", "--help"])


class DataOnly(unittest.TestCase):
    def run_main(self, command):
        out = io.StringIO()
        with redirect_stdout(out):
            code = conformance.main(["conformance.py", "--readonly", "--"] + command)
        return code, out.getvalue()

    def test_a_provider_with_data_and_no_account_or_orders_passes_and_says_what_was_not_run(self):
        code, text = self.run_main(peer("0.2", "0.2", "data"))
        self.assertEqual(code, 0, text)
        self.assertNotIn("FAIL", text)
        self.assertIn("適合: 落ちた検査なし", text)
        # 口座も注文も無いことは「対象なし」と言う。落ちない。
        self.assertIn("rules.ruleset は注文の機能", text)
        self.assertIn("account.balance を宣言していない", text)
        self.assertIn("account.positions を宣言していない", text)
        # 宣言の形だけ確認した物は、全部合格と読ませない。
        self.assertIn("PART  12", text)
        self.assertIn("ただし実データの検査は未実行: 12", text)

    def test_a_provider_that_declares_orders_must_name_its_ruleset(self):
        code, text = self.run_main(peer("0.1", "0.2", "orders-without-rules"))
        self.assertEqual(code, 1, text)
        self.assertIn("FAIL  2 spec", text)
        self.assertIn("rules.ruleset", text)


class HandedSecret(unittest.TestCase):
    """隣の provider.json が secret を宣言していれば、検査は作り物の鍵を hello に渡し、その値が標準エラーに出たら落とす(語に頼らない)。"""

    def run_with(self, kind, declare=True, **flags):
        import tempfile
        with tempfile.TemporaryDirectory() as folder:
            script = os.path.join(folder, "peer.py")
            with open(script, "w", encoding="utf-8") as handle:
                handle.write("# the peer is the test file itself; this file only stands beside provider.json\n")
            if declare:
                with open(os.path.join(folder, "provider.json"), "w", encoding="utf-8") as handle:
                    json.dump({"name": "peer", "version": "1", "params": [{"name": "subscription_key", "kind": "secret", "label": "x"}]}, handle)
            command = peer("0.1", "0.2", kind) + [script]
            before = conformance.PROBE_SECRET
            conformance.PROBE_SECRET = flags.get("probe", True)
            try:
                conformance.check_process(command, False)
            finally:
                conformance.PROBE_SECRET = before

    def test_a_provider_that_writes_the_handed_key_to_stderr_fails_without_showing_the_line(self):
        with self.assertRaises(AssertionError) as why:
            self.run_with("echo-secret")
        text = str(why.exception)
        self.assertIn("作り物の鍵の値(の一部)が出ている(1 行", text)
        self.assertNotIn(conformance.FAKE_SECRET, text)

    def test_the_first_six_characters_alone_are_caught(self):
        with self.assertRaises(AssertionError) as why:
            self.run_with("echo-secret-part")
        self.assertIn("作り物の鍵の値(の一部)が出ている", str(why.exception))

    def test_a_provider_that_takes_the_key_and_writes_nothing_passes(self):
        self.run_with("quiet-secret")

    def test_nothing_is_handed_without_a_declaration_or_with_the_flag(self):
        # 宣言が隣に無い: 作り物の鍵は渡さない(提供元の鍵なしの動きを変えない)=書く相手も、書く物が無いので通る。
        self.run_with("echo-secret", declare=False)
        # --no-secret-probe: 渡さない。
        self.run_with("echo-secret", probe=False)

    def test_only_the_names_declared_as_secret_are_handed(self):
        command = peer("0.1", "0.2")
        self.assertEqual(conformance.secrets_to_hand(command), {})
        import tempfile
        with tempfile.TemporaryDirectory() as folder:
            script = os.path.join(folder, "p.py")
            open(script, "w").close()
            with open(os.path.join(folder, "provider.json"), "w", encoding="utf-8") as handle:
                json.dump({"params": [{"name": "host", "kind": "string"}, {"name": "api_key", "kind": "secret"}, "x", {"kind": "secret"}]}, handle)
            self.assertEqual(conformance.secrets_to_hand([script]), {"api_key": conformance.FAKE_SECRET})
            self.assertEqual(list(conformance.handed_pieces()), [conformance.FAKE_SECRET, conformance.FAKE_SECRET[:6], conformance.FAKE_SECRET[-6:]])


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--peer":
        serve(sys.argv[2], sys.argv[3], sys.argv[4])
    else:
        unittest.main(verbosity=2, testRunner=unittest.TextTestRunner(stream=sys.stdout, verbosity=2))
