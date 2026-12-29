#!/usr/bin/env python3
"""系列の見本(provider.py)の検査。provider.py を、日ごとの取り込みの時刻(毎日 17:30 JST)
で受け取り、data.md 4.23 の決まりだけで「各時刻に見える値」と「その時の判断」を出し、手で書いた表
(story.json。QuantsDig の試験 crates/qrp-qql/tests/series_pit_table.rs と同じ物語・同じ値)と比べる。標準ライブラリだけ。
QuantsDig 本体の読み方の小さな写しで、プロバイダーが守ることを確かめる道具ではなく、決まりを読んで自分の実装と
比べるための物です(プロバイダーが負う約束は docs/spec/provider.md 4.8)。

使い方(リポジトリの外から):
    python3 story_check.py             # 同じ場所の provider.py と story.json を使う
    python3 story_check.py --mutate N  # 決まりを1つ壊した読み手で、表と食い違う(検出される)ことを見る
    python3 story_check.py --lang en   # 出力を英語にする(既定は日本語。行の並びと終了コードは同じ)

読み手がやっていること(根拠の節):
  * 取り込み: 前回の next_cursor で data.read を呼ぶ。最初の1回(complete まで)は過去分、その後はふだん。(provider.md 4.8)
  * 読める最初の時刻: ふだん = max(公表, 受け取り)(公表が無ければ受け取り)。過去分 = 公表(無ければ読まない)。(data.md 4.23 の表)
  * 足さない行: 「その行が読めるようになる時刻の見え方」がもう同じ値を言っていて、(自分の受け取りの時刻から読める行、
    または比べた相手と同じ時刻から読める行)の時。比べる相手 = その時刻までに読めるようになった行の最後。(data.md 4.23 足すだけ)
  * 時刻 T の見え方: usable_from が T 以下の行から、観測日ごとに最後に読めるようになった1行(同じ時刻なら後から受け取った方)。
"""

import argparse
import json
import os
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from decimal import Decimal

HERE = os.path.dirname(os.path.abspath(__file__))
JST = timezone(timedelta(hours=9))

# `--lang en` の時は、日本語の文を英語にする関数(story_check_en.py)。日本語の時は None で、文はそのまま出る。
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


def jst(text):
    return datetime.strptime("2026-" + text, "%Y-%m-%d %H:%M").replace(tzinfo=JST).astimezone(timezone.utc)


def stamp(moment):
    return moment.strftime("%Y-%m-%dT%H:%M:%SZ")


class Source:
    """プロバイダーを、取得元の「今」を決めて1回ずつ起動して頼む(provider.py は STORY_NOW を読む)。"""

    def __init__(self, path):
        self.path = path

    def read(self, now, params):
        env = dict(os.environ, STORY_NOW=stamp(now))
        proc = subprocess.Popen([sys.executable, "-B", self.path], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, env=env, text=True, encoding="utf-8")
        lines = [
            {"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.4"}}},
            {"id": 2, "method": "data.read", "params": params},
            {"id": 3, "method": "shutdown", "params": {}},
        ]
        out, _ = proc.communicate("".join(json.dumps(line) + "\n" for line in lines))
        replies = {json.loads(line)["id"]: json.loads(line) for line in out.splitlines() if line.strip()}
        if "error" in replies[2]:
            raise RuntimeError("data.read: %r" % replies[2]["error"])
        return replies[2]["result"]


class Relation:
    """宣言された relation(data.md 4.23)の、読み側の小さな参照実装。"""

    def __init__(self, mutate=0):
        self.rows = []  # dict(period, value, usable(None=読まない), fetched, order)
        self.mutate = mutate

    def view(self, at):
        best = {}
        for row in self.rows:
            if row["usable"] is None or row["usable"] > at:
                continue
            key = (row["usable"], row["order"])
            if self.mutate == 2:  # 壊す: 同じ時刻の2行で、先に受け取った方を採る
                key = (row["usable"], -row["order"])
            if row["period"] not in best or key > best[row["period"]][0]:
                best[row["period"]] = (key, row["value"])
        return {period: item[1] for period, item in best.items()}

    def add(self, entity_row, fetched, ordinary):
        published = entity_row.get("published_at")
        if published is not None:
            published = datetime.strptime(published, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
        if ordinary:
            usable = max(published, fetched) if published is not None else fetched
            if self.mutate == 1 and published is not None:  # 壊す: 公表の時刻だけで読める時刻を決める
                usable = published
        else:
            usable = published  # 公表が無ければ None(読まない)
        value = Decimal(entity_row["fields"]["catch_t"])
        period = entity_row["period"]
        # 足さない行の判定
        if self.mutate != 3 and usable is not None:
            before = [row for row in self.rows if row["period"] == period and row["usable"] is not None
                      and row["usable"] <= usable]
            if before:
                last = max(before, key=lambda row: (row["usable"], row["order"]))
                if last["value"] == value and (usable == fetched and ordinary or usable == last["usable"]):
                    return False
        self.rows.append({"period": period, "value": value, "usable": usable, "fetched": fetched,
                          "order": len(self.rows)})
        return True


def judge(seen, period):
    """判断の規則(story.json の judgement.rule): 判断日の観測日の値が、見えて 105 以上なら買い、
    見えて 105 未満なら見送り、見えなければ判断なし。"""
    if period not in seen:
        return "none"
    return "buy" if seen[period] >= 105 else "pass"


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
            catalog = catalog_of("story_check_en")
        except (ImportError, OSError):
            print("--lang en needs story_check_en.py next to story_check.py", file=sys.stderr)
            return 2
        _TR = catalog.translator()
        doc = {"epilog": catalog.EN_DOC, "formatter_class": argparse.RawDescriptionHelpFormatter}
    ap = argparse.ArgumentParser(**doc)
    ap.add_argument("--lang", choices=["ja", "en"], default="ja", help=tr("出力の言語(既定は ja)"))
    ap.add_argument("--mutate", type=int, default=0, help=tr("決まりを1つ壊す(1: 公表だけで読める時刻 2: 同時刻は先の行 3: 言い直しを全部足す)"))
    ap.add_argument("--provider", default=os.path.join(HERE, "provider.py"))
    ap.add_argument("--table", default=os.path.join(HERE, "story.json"))
    args = ap.parse_args()

    table = json.load(open(args.table, encoding="utf-8"))
    source = Source(args.provider)
    relation = Relation(args.mutate)

    cursor = None
    caught_up = False

    def pull(now):
        nonlocal cursor, caught_up
        params = {"dataset": "catch.d1"}
        if cursor is not None:
            params["cursor"] = cursor
        page = source.read(now, params)
        added = sum(relation.add(row, now, ordinary=caught_up) for row in page["rows"])
        cursor = page["next_cursor"]
        if page.get("complete"):
            caught_up = True  # complete まで届いた後はふだんの取り込み(provider.md 4.8)
        return len(page["rows"]), added

    log = [(tr("03-02 09:00 過去分"),) + pull(jst("03-02 09:00"))]
    for day in range(2, 11):
        when = "03-%02d 17:30" % day
        log.append((when,) + pull(jst(when)))

    failures = 0

    def check(name, got, want):
        nonlocal failures
        ok = got == want
        failures += 0 if ok else 1
        print("%s  %s" % ("PASS" if ok else "FAIL", tr(name)) + ("" if ok else tr("\n      得た %r\n      表   %r") % (got, want)))

    print(tr("# 取り込み(受け取った行, 足した行)"))
    for item in log:
        print(tr("  %-18s 受け取り %d 行, 足した %d 行") % item)
    check("r9(同じ値の言い直し)は足されない: 03-06 の取り込みで 2 行受け取り 1 行足す", log[5][1:], (2, 1))

    print(tr("# 各時刻に見える値(story.json の view)"))
    moments = {}
    for label, want in table["view"].items():
        when = label.split(" ", 1)[1] if label.startswith("T") else label
        at = jst(when)
        moments[label] = at
        got = {"02-27" if False else period[5:]: str(value) for period, value in relation.view(at).items()}
        check(label, got, {k: str(v) for k, v in want.items()})

    print(tr("# 判断(story.json の judgement。判断日の観測日の値で決める)"))
    days = {"T1": "03-02", "T2": "03-03", "T3": "03-04", "T4": "03-05", "T5": "03-06", "T6": "03-09", "T7": "03-10"}
    latest = {}
    for label, at in moments.items():
        key = label.split(" ")[0]
        if key not in days:
            continue
        seen = relation.view(at)
        got = judge(seen, "2026-" + days[key])
        check("%s %s の判断" % (key, days[key]), got, table["judgement"][key])
        latest[key] = judge(relation.view(jst("03-31 00:00")), "2026-" + days[key])
    print(tr("# 最新の値で判断し直すと(先読み)"))
    differ = [k for k in ("T1", "T2", "T3", "T4") if latest[k] != table["judgement"][k]]
    for key in ("T1", "T2", "T3", "T4"):
        print(tr("  %s: 当時 %s / 最新の値 %s") % (key, table["judgement"][key], latest[key]))
    check("最新の値で判断すると T1〜T4 の4件すべてが変わる(空振りでない)", differ, ["T1", "T2", "T3", "T4"])

    print()
    print(tr("結果: %s") % (tr("全部合格") if failures == 0 else tr("%d 件が表と違う") % failures))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
