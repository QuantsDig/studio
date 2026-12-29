# -*- coding: utf-8 -*-
"""English texts for story_check.py (`--lang en`). The Japanese text of each message is the key, as it is written in
story_check.py; the English is the value (the same %-placeholders in the same order). story_check.py is the original: when a
Japanese message changes, change its key here (the test `i18n_catalog_test.py` fails until the two agree)."""

import re

EN = {
    "# 取り込み(受け取った行, 足した行)": "# intake (rows received, rows added)",
    "r9(同じ値の言い直し)は足されない: 03-06 の取り込みで 2 行受け取り 1 行足す": "r9 (the same values said again) is not added: the intake of 03-06 receives 2 rows and adds 1",
    "# 各時刻に見える値(story.json の view)": "# values visible at each time (view of story.json)",
    "# 判断(story.json の judgement。判断日の観測日の値で決める)": "# decisions (judgement of story.json; decided by the value of the observation day on the decision day)",
    "# 最新の値で判断し直すと(先読み)": "# deciding again with the latest values (look-ahead)",
    "最新の値で判断すると T1〜T4 の4件すべてが変わる(空振りでない)": "deciding with the latest values changes all four of T1 to T4 (it is not a miss)",
    "決まりを1つ壊す(1: 公表だけで読める時刻 2: 同時刻は先の行 3: 言い直しを全部足す)": "break one rule (1: the time a row can be read comes from the publication only; 2: of two rows at the same time, take the earlier; 3: add every restatement)",
    "結果: %s": "result: %s",
    "03-02 09:00 過去分": "03-02 09:00 past rows",
    "  %-18s 受け取り %d 行, 足した %d 行": "  %-18s received %d row(s), added %d row(s)",
    "%s %s の判断": "decision of %s %s",
    "  %s: 当時 %s / 最新の値 %s": "  %s: then %s / latest values %s",
    "全部合格": "all passed",
    "%d 件が表と違う": "%d differ from the table",
    "\n      得た %r\n      表   %r": "\n      got   %r\n      table %r",
    "出力の言語(既定は ja)": "output language (the default is ja)",
}

# The explanation shown at the end of `--help` in English (the module docstring of story_check.py).
EN_DOC = "A check of the series sample (provider.py). It takes provider.py in with the daily intake times (every day 17:30 JST), derives \"the value visible at each time\" and \"the decision made then\" using only the rules of data.md 4.23, and compares them with the hand-written table (story.json; the same story and the same values as QuantsDig's test crates/qrp-qql/tests/series_pit_table.rs). Standard library only.\nIt is a small copy of how QuantsDig reads. It is not a tool that checks what a provider must keep; it is something to read the rules from and compare with your own implementation (the promises a provider owes are in docs/spec/provider.md 4.8).\n\nUsage (from outside the repository):\n    python3 story_check.py             # uses provider.py and story.json in the same place\n    python3 story_check.py --mutate N  # with a reader that breaks one rule, see that it disagrees with the table (it is detected)\n    python3 story_check.py --lang en   # print in English (the default is Japanese; the same lines and the same exit code)\n"

_HOLE = re.compile(r"%[-0-9.]*[sdrf]")


def translator():
    """A function that turns a Japanese message of story_check.py into English: a message written as it is in the source
    (with its %-holes) by lookup, and one already filled in by matching the holes. What is not in the catalog is
    returned as it is."""
    templates = []
    for ja, en in EN.items():
        if _HOLE.search(ja):
            parts = _HOLE.split(ja)
            pattern = "^" + "(.*?)".join(re.escape(part) for part in parts) + "$"
            templates.append((sum(len(part) for part in parts), re.compile(pattern, re.S), _HOLE.sub("%s", en)))
    templates.sort(key=lambda item: -item[0])

    def tr(text):
        text = str(text)
        if text in EN:
            return EN[text]
        for _, pattern, en in templates:
            found = pattern.match(text)
            if found:
                return en % found.groups()
        return text

    return tr
