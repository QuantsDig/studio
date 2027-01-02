#!/usr/bin/env python3
"""キットの検査(conformance.py・pit_check.py)が、QuantsDig 本体(Service)の判定と食い違わないことの試験。

キットは「本体が使わない・断る物」だけを落とす。本体の判定は表 crates/qrp-cli/tests/golden/provider_data_verdicts.json に
ひとまとめにしてあり、本体の側(Rust の provider_data/verdict_table_test.rs)が表を本体の関数で確かめる。この試験は、
同じ表をキットの側の写し(`service_declaration`・`service_page_problem`・`service_storable`)で確かめる。

  * 表の全部の場合で、写しの判定が表と同じ(本体が「使う・受け入れる」と言う物を、写しが落とさない)。
  * 2つの道具(conformance.py・pit_check.py)の写しが、同じ文面である。
  * わざと間違えるプロバイダー(mistakes_provider.py)の間違いごとに、conformance.py・pit_check.py が表
    crates/qrp-cli/tests/golden/provider_mistakes.json のとおりに落とす・落とさない。同じ表を、本体の側
    (Rust の provider_data/mistakes_test.rs)が、実際に本体の関数へ流して確かめる。

キット(scripts/provider-kit.mjs)には入れない。道具そのものの試験。

    python3 examples/provider-mock/service_verdicts_test.py
"""

import ast
import importlib.util
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SERIES = os.path.join(os.path.dirname(HERE), "provider-series")
GOLDEN = os.path.join(os.path.dirname(os.path.dirname(HERE)), "crates", "qrp-cli", "tests", "golden")
MIRRORED = re.compile(r"^(SERVICE_[A-Z_]+|_?service_[a-z_]+)$")


def load(name, folder):
    spec = importlib.util.spec_from_file_location(name, os.path.join(folder, name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def table(name):
    with open(os.path.join(GOLDEN, name), encoding="utf-8") as handle:
        return json.load(handle)


def mirrored_parts(path):
    """道具のソースの、本体の判定の写し(名前が SERVICE_・service_ で始まる定数と関数)を、構文木の形で。"""
    with open(path, encoding="utf-8") as handle:
        tree = ast.parse(handle.read())
    parts = {}
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.ClassDef)):
            name = node.name
        elif isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name):
            name = node.targets[0].id
        else:
            continue
        if MIRRORED.match(name):
            parts[name] = ast.dump(node)
    return parts


TOOLS = [("conformance", HERE), ("pit_check", SERIES)]


class Mirror(unittest.TestCase):
    verdicts = table("provider_data_verdicts.json")

    def test_the_two_tools_carry_the_same_mirror(self):
        a = mirrored_parts(os.path.join(HERE, "conformance.py"))
        b = mirrored_parts(os.path.join(SERIES, "pit_check.py"))
        self.assertGreaterEqual(len(a), 10)
        self.assertEqual(sorted(a), sorted(b))
        for name in a:
            self.assertEqual(a[name], b[name], name)

    def test_the_lists_are_the_tables(self):
        for name, folder in TOOLS:
            tool = load(name, folder)
            self.assertEqual(list(tool.SERVICE_ENTITY_KINDS), self.verdicts["entity_kinds"], name)
            self.assertEqual(list(tool.SERVICE_BUILTIN_SOURCES), self.verdicts["builtin_sources"], name)
            self.assertEqual(list(tool.SERVICE_RESERVED_COLUMNS), self.verdicts["reserved_columns"], name)

    def test_every_declaration_case_gets_the_services_verdict(self):
        for name, folder in TOOLS:
            tool = load(name, folder)
            for case in self.verdicts["declarations"]:
                verdict, reason, shown = tool.service_declaration(case["provider"], case["data"], case["dataset"])
                self.assertEqual(verdict, case["verdict"], "%s: %s" % (name, case["case"]))
                if verdict not in ("used", "ignored"):
                    self.assertTrue(reason, case["case"])
                    self.assertEqual(reason.count("%"), len(shown), case["case"])  # 穴の数と値の数が合う

    def test_every_answer_case_gets_the_services_verdict(self):
        for name, folder in TOOLS:
            tool = load(name, folder)
            for case in self.verdicts["rows"]:
                asked = tuple(case["asked"]) if case["asked"] else (None, None)
                problem = tool.service_page_problem(case["answer"], case["dated"], [tuple(f) for f in case["fields"]], asked)
                self.assertEqual("ok" if problem is None else "bad", case["verdict"], "%s: %s" % (name, case["case"]))
                if problem is not None:
                    self.assertEqual(problem[0].count("%"), len(problem[1]), case["case"])

    def test_every_terms_case_gets_the_services_reading(self):
        for name, folder in TOOLS:
            tool = load(name, folder)
            for case in self.verdicts["storable"]:
                got = tool.service_storable(
                    {"terms": case["entry_terms"]} if "entry_terms" in case else {},
                    {"terms": case["data_terms"]} if "data_terms" in case else {},
                    {"terms": case["spec_terms"]} if "spec_terms" in case else {})
                self.assertEqual(got, case["verdict"], "%s: %s" % (name, case["case"]))


def start_command(words):
    """pit_check.py の --provider に渡す1本の文字列(空白・引用符を含む語は引用符で囲む)。pit_check.py の読み方に合わせる:
    Windows は語を "" で囲む(subprocess.list2cmdline)、それ以外は shlex の引用符。"""
    return subprocess.list2cmdline(words) if os.name == "nt" else shlex.join(words)


def run_tool(args, mistake):
    env = dict(os.environ, MISTAKE=mistake, PYTHONDONTWRITEBYTECODE="1")
    proc = subprocess.run([sys.executable] + args, capture_output=True, text=True, encoding="utf-8", env=env, cwd=HERE)
    return proc.returncode, proc.stdout + proc.stderr


class Mistakes(unittest.TestCase):
    cases = table("provider_mistakes.json")["mistakes"]
    provider = os.path.join(HERE, "mistakes_provider.py")

    def test_conformance_stops_what_the_service_would_not_use(self):
        for case in self.cases:
            code, text = run_tool([os.path.join(HERE, "conformance.py"), "--readonly", "--", sys.executable, self.provider], case["mistake"])
            failed = [line for line in text.splitlines() if line.startswith("FAIL")]
            self.assertEqual(["12"] if failed else [], [line.split()[1] for line in failed], "%s\n%s" % (case["mistake"], text))
            self.assertEqual("fail" if failed else "pass", case["conformance"], "%s\n%s" % (case["mistake"], text))
            self.assertEqual(code, 1 if failed else 0, case["mistake"])

    def test_pit_check_says_what_it_says_of_each_mistake(self):
        self.pit_check_says_what_it_says_of_each_mistake(self.provider)

    def test_the_same_when_the_provider_and_python_are_in_a_path_with_spaces_and_japanese(self):
        # --provider は1本の文字列なので、空白・日本語・引用符のあるパスは、引用符で囲んで渡す(provider-series の README)。
        folder = tempfile.mkdtemp(prefix="空白 と 日本語 's ")
        try:
            moved = os.path.join(folder, "my provider.py")
            shutil.copyfile(self.provider, moved)
            self.pit_check_says_what_it_says_of_each_mistake(moved)
        finally:
            shutil.rmtree(folder, ignore_errors=True)

    def pit_check_says_what_it_says_of_each_mistake(self, provider):
        command = start_command([sys.executable, provider])
        for case in self.cases:
            code, text = run_tool([os.path.join(SERIES, "pit_check.py"), "--provider", command, "--env-pass", "MISTAKE"], case["mistake"])
            lines = [line for line in text.splitlines() if re.match(r"(合格|失敗|注意)\s+C0 ", line)]
            if code == 3:
                said = "not started"
            elif any(line.startswith("失敗") for line in lines):
                said = "C0 FAIL"
            elif any(line.startswith("注意") for line in lines):
                said = "C0 NOTE"
            else:
                said = "pass"
            self.assertEqual(said, case["pit_check"], "%s\n%s" % (case["mistake"], text))


if __name__ == "__main__":
    unittest.main(testRunner=unittest.TextTestRunner(stream=sys.stdout))
