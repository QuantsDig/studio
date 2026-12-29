#!/usr/bin/env python3
"""検査の道具3つ(conformance.py・story_check.py・pit_check.py)の英語の出力(`--lang en`)の試験。

日本語の文が原文で、英語の文は横のカタログ(`<道具>_en.py`)にある。この試験は、次を固定する。

  * 道具のソースにある日本語の文(docstring とコメントを除く)が、全部カタログに載っている。カタログに余分な文が無い
    (日本語の文を直した時に、カタログの鍵も直し忘れない)。
  * 英語の文は、日本語と同じ順の同じ種類の穴(%s・%d・%r)を持ち、日本語を含まない。
  * 同じ入力で `--lang en` と日本語の既定を流すと、行の数・行の頭の言葉・終了コードが同じで、英語の出力に日本語が残らない
    (落ちる検査の文も含む)。日本語の出力そのものは、別の試験(kit_tools.rs など)が見ている。

キット(scripts/provider-kit.mjs)には入れない(キットの利用者の物ではなく、道具そのものの試験)。

    python3 examples/provider-mock/i18n_catalog_test.py
"""

import ast
import importlib.util
import os
import re
import subprocess
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SERIES = os.path.join(os.path.dirname(HERE), "provider-series")
CJK = re.compile(r"[\u3000-\u30ff\u4e00-\u9fff\uff00-\uffef]")
HOLE = re.compile(r"%[-0-9.]*([sdrf])")

TOOLS = [
    ("conformance", HERE),
    ("story_check", SERIES),
    ("pit_check", SERIES),
]


def literals(path):
    """ソースの日本語を含む文字列(docstring を除く)。"""
    tree = ast.parse(open(path, encoding="utf-8").read())
    docs = set()
    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.FunctionDef, ast.ClassDef)) and node.body:
            first = node.body[0]
            if isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant) and isinstance(first.value.value, str):
                docs.add(id(first.value))
    return {
        node.value
        for node in ast.walk(tree)
        if isinstance(node, ast.Constant) and isinstance(node.value, str) and id(node) not in docs and CJK.search(node.value)
    }


def catalog(name, folder):
    spec = importlib.util.spec_from_file_location(name + "_en", os.path.join(folder, name + "_en.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def run(folder, script, *args, lang=None):
    command = [sys.executable, os.path.join(folder, script)]
    if lang:
        command += ["--lang", lang]
    proc = subprocess.run(command + list(args), capture_output=True, text=True, encoding="utf-8", cwd=folder)
    return proc.returncode, proc.stdout + proc.stderr


def shape(text):
    """行の数と、行の頭の言葉(PASS・FAIL・SKIP・PART・# など。英語では桁をそろえた語が違うので先頭の1語の種類で)。"""
    kinds = {"PASS": "p", "合格": "p", "FAIL": "f", "失敗": "f", "SKIP": "s", "PART": "a", "UNTESTED": "u", "未検査": "u",
             "NOTE": "n", "注意": "n"}
    out = []
    for line in text.splitlines():
        out.append(kinds.get(line.split(" ", 1)[0], "#" if line.startswith("#") else "." if line.strip() else ""))
    return out


class Catalogs(unittest.TestCase):
    def test_every_japanese_message_has_an_english_one_and_no_more(self):
        for name, folder in TOOLS:
            keys = set(catalog(name, folder).EN)
            found = literals(os.path.join(folder, name + ".py"))
            self.assertEqual(sorted(found - keys), [], "%s.py: not in %s_en.py" % (name, name))
            self.assertEqual(sorted(keys - found), [], "%s_en.py: not in %s.py (changed in the source?)" % (name, name))

    def test_english_keeps_the_holes_in_order_and_has_no_japanese(self):
        for name, folder in TOOLS:
            module = catalog(name, folder)
            for ja, en in module.EN.items():
                self.assertEqual(HOLE.findall(ja), HOLE.findall(en), "%s_en.py: %r" % (name, ja))
                self.assertIsNone(CJK.search(en), "%s_en.py: Japanese left in %r" % (name, en))
            doc = getattr(module, "EN_DOC", None)
            if doc:
                self.assertIsNone(CJK.search(doc), "%s_en.py: Japanese left in EN_DOC" % name)

    def test_a_filled_in_message_is_translated(self):
        tr = catalog("conformance", HERE).translator()
        self.assertEqual(tr("同じ client_id の注文は1つ(idempotency=ro): 3件"), "one order for the same client_id (idempotency=ro): 3 found")
        self.assertEqual(tr("not in the catalog"), "not in the catalog")


class Outputs(unittest.TestCase):
    def same_story(self, folder, script, *args):
        code_ja, ja = run(folder, script, *args)
        code_en, en = run(folder, script, *args, lang="en")
        self.assertEqual(code_en, code_ja, en)
        self.assertEqual(shape(en), shape(ja), "%s\n---\n%s" % (ja, en))
        self.assertIsNone(CJK.search(en), "Japanese left in the English output:\n" + en)
        return code_en, en

    def test_conformance_against_the_mock_and_a_failing_peer(self):
        mock = os.path.join(HERE, "mock_provider.py")
        code, text = self.same_story(HERE, "conformance.py", "--mock", "--", sys.executable, mock)
        self.assertEqual(code, 0, text)
        self.assertIn("Conformance: no check failed", text)
        # The mock declares order features: --readonly fails it, with a message of an assertion.
        code, text = self.same_story(HERE, "conformance.py", "--readonly", "--", sys.executable, mock)
        self.assertEqual(code, 1, text)
        self.assertIn("FAIL", text)
        self.assertIn("cannot be used with a provider that declares", text)
        # SKIP and PART lines, from the synthetic bars sample.
        sample = os.path.join(os.path.dirname(HERE), "provider-synth-bars", "provider.py")
        if os.path.exists(sample):
            code, text = self.same_story(HERE, "conformance.py", "--readonly", "--", sys.executable, sample)
            self.assertEqual(code, 0, text)
            self.assertIn("PART", text)
            self.assertIn("But the checks on real data were not run", text)

    def test_the_usage_in_english(self):
        code, text = run(HERE, "conformance.py", lang="en")
        self.assertEqual(code, 2)
        self.assertIsNone(CJK.search(text))
        self.assertIn("--lang en", text)

    def test_story_check(self):
        code, text = self.same_story(SERIES, "story_check.py")
        self.assertEqual(code, 0, text)
        self.assertIn("result: all passed", text)
        for broken in ("1", "2", "3"):
            code, text = self.same_story(SERIES, "story_check.py", "--mutate", broken)
            self.assertEqual(code, 1, text)
            self.assertIn("differ from the table", text)

    def test_pit_check(self):
        code, text = self.same_story(SERIES, "pit_check.py")
        self.assertEqual(code, 2, text)  # nothing fails; one property (C3, one key) is untested
        code, text = self.same_story(SERIES, "pit_check.py", "--self-test")
        self.assertEqual(code, 0, text)
        self.assertIn("all as expected", text)
        code, text = self.same_story(SERIES, "pit_check.py", "--dry-run")
        self.assertEqual(code, 0, text)
        # A refusal to start is said in English on stderr.
        code, text = self.same_story(SERIES, "pit_check.py", "--provider", "no-such-command-xyz")
        self.assertEqual(code, 3, text)
        self.assertIn("cannot start the provider", text)

    def test_isolated_mode_finds_the_catalog_next_to_the_tool(self):
        for folder, script, args in [(HERE, "conformance.py", []), (SERIES, "story_check.py", []), (SERIES, "pit_check.py", ["--dry-run"])]:
            command = [sys.executable, "-I", os.path.join(folder, script), "--lang", "en"] + args
            proc = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", cwd=folder)
            self.assertIn(proc.returncode, (0, 2), proc.stdout + proc.stderr)
            self.assertNotIn("needs", proc.stderr)
            self.assertIsNone(CJK.search(proc.stdout + proc.stderr))

    def test_help_is_in_english_only_when_asked(self):
        _, ja = run(SERIES, "pit_check.py", "--help")
        _, en = run(SERIES, "pit_check.py", "--help", lang="en")
        self.assertIsNotNone(CJK.search(ja))
        self.assertIsNone(CJK.search(en), en)


if __name__ == "__main__":
    unittest.main(verbosity=2, testRunner=unittest.TextTestRunner(stream=sys.stdout, verbosity=2))
