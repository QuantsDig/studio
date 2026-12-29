#!/usr/bin/env python3
"""わざと間違えるプロバイダー(試験用。キットには入れない・配らない)。

系列の dataset を1つだけ宣言し、環境変数 MISTAKE の値に応じて宣言か答えを1か所だけ壊す。何も壊さなければ、
本体(QuantsDig の Service)が取り込む正しいプロバイダー。壊し方の一覧は MISTAKES(宣言)と ROW_MISTAKES(答え)。

使う試験:
  * service_verdicts_test.py … conformance.py と pit_check.py が、本体が断る間違いを落とし、本体が受け入れる
    違いは落とさないこと(下の表の「kit」の欄)。
  * crates/qrp-cli/src/provider_data/mistakes_test.rs … 同じ間違いを、本体の resolve・fetch に実際に流して
    本体がどうするか(使わない・回ごと断る・受け入れる)を確かめる。
値はすべて作りもの(実在の銘柄・実データではない)。標準ライブラリだけ。
"""

import json
import os
import sys

NAME = "mistakes-provider"
VERSION = "0.1.0"
DATASET = "bars.d1"

# 宣言の間違い(MISTAKE の値 → spec の dataset を壊す関数)。"kit" は、直した後のキットがどうするか:
#   caught = conformance.py が落とす、same = 本体も受け入れるので落とさない(間違いではない)。
MISTAKES = {
    "noaccess": lambda d: d.pop("access"),
    "upper": lambda d: d["fields"][0].update(name="Open"),
    "float": lambda d: d["fields"][0].update(type="float"),
    "entitykind": lambda d: d["entity"].update(kind="equity"),
    "avail": lambda d: d["publication"].update(availability="daily"),
    "unit": lambda d: d["fields"][0].update(unit="yen!!"),
    "noid": lambda d: d.pop("id"),
    "idupper": lambda d: d.update(id="Bars.D1"),
    "norate": lambda d: d.pop("rate_limit"),
    "freq": lambda d: d["period"].update(frequency="daily"),
    "dupfield": lambda d: d["fields"][1].update(name="open"),
    "fieldcol": lambda d: d["fields"][1].update(name="period"),
    "nodescr": lambda d: d["fields"][0].pop("description"),
}

SOURCE = [
    ("QA100", "2026-03-02", {"open": "11", "close": "12", "volume": "120"}, "2026-03-02T08:00:00Z"),
    ("QA100", "2026-03-03", {"open": "12", "close": "13", "volume": "90"}, "2026-03-03T08:00:00Z"),
    ("QA200", "2026-03-02", {"open": "5", "close": "6", "volume": "40"}, "2026-03-04T01:00:00Z"),
]


def dataset():
    d = {
        "id": DATASET, "shape": "series", "schema_version": 1, "title": "made up bars",
        "entity": {"kind": "instrument", "scheme": "JP_CODE"},
        "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
        "fields": [{"name": n, "type": "decimal", "unit": "jpy", "description": n} for n in ("open", "close", "volume")],
        "publication": {"stamped": True, "availability": "instant"},
        "storage": {"sealed": False}, "access": "GRANTED", "rate_limit": "1000/s",
        "terms": {"storable": "UNKNOWN" if os.environ.get("MISTAKE") == "terms" else "YES"},
    }
    mistake = MISTAKES.get(os.environ.get("MISTAKE", ""))
    if mistake:
        mistake(d)
    return d


def spec():
    return {"provider": {"name": NAME, "version": VERSION}, "protocol": {"min": "0.1", "max": "0.2"},
            "kind": "external", "execution": "API", "connection": {"always_on": False},
            "features": {}, "markets": {}, "data": {"datasets": [dataset()]},
            "terms": {"compute_ok": "UNKNOWN", "storable": "UNKNOWN", "redistribute": "NO", "source": []}}


def read(params):
    if params.get("dataset") not in (DATASET, "Bars.D1"):  # 2つ目は、idupper(id を大文字にする間違い)の id
        return None
    if params.get("cursor") is not None:
        return {"rows": [], "next_cursor": params["cursor"], "complete": True}
    mistake = os.environ.get("MISTAKE", "")
    rows = []
    for entity, period, fields, published in SOURCE:
        if params.get("period_from") and period < params["period_from"]:
            continue
        if params.get("period_to") and period >= params["period_to"]:
            continue
        row = {"entity": entity, "period": period, "fields": dict(fields), "published_at": published}
        if mistake == "numvalue":
            row["fields"]["close"] = float(fields["close"])
        elif mistake == "badperiod":
            row["period"] = period.replace("-", "/")
        elif mistake == "badpub":
            row["published_at"] = published.replace("T", " ").replace("Z", "")
        elif mistake == "undeclared":
            row["fields"]["vwap"] = "1"
        elif mistake == "nullfield":
            row["fields"]["volume"] = None
        elif mistake == "ignoreperiod":
            pass
        rows.append(row)
    if mistake == "ignoreperiod" and (params.get("period_from") or params.get("period_to")):
        rows = [dict(entity=e, period=p, fields=dict(f), published_at=t) for e, p, f, t in SOURCE]
    return {"rows": rows, "next_cursor": "c1", "complete": True}


def main():
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        request = json.loads(line)
        method, params, rid = request["method"], request.get("params") or {}, request["id"]
        error = None
        if method == "hello":
            wanted = params.get("protocol") or {}
            version = lambda text: tuple(int(x) for x in text.split("."))
            best = min(version(wanted.get("max", "0.0")), (0, 2))
            if best < max(version(wanted.get("min", "0.0")), (0, 1)) or best[0] != 0:
                error = {"code": "PROTOCOL_MISMATCH", "message": "no common version", "retryable": False,
                         "needs_human": False, "detail": {"provider": {"min": "0.1", "max": "0.2"}}}
                result = None
            else:
                result = {"protocol": "%d.%d" % best, "provider": {"name": NAME, "version": VERSION}, "epoch": "e-1",
                          "instance": {"id": "i-1", "started_at": "2026-03-01T00:00:00Z"}, "now": "2026-03-10T00:00:00Z"}
        elif method == "spec":
            result = spec()
        elif method == "ping":
            result = {"at": "2026-03-10T00:00:00Z"}
        elif method == "shutdown":
            result = {}
        elif method == "data.read":
            result = read(params)
            if result is None:
                error = {"code": "NOT_SUPPORTED", "message": "dataset is not declared", "retryable": False, "needs_human": False}
        else:
            error = {"code": "METHOD_NOT_FOUND", "message": method, "retryable": False, "needs_human": False}
        reply = {"id": rid, "error": error} if error else {"id": rid, "result": result}
        sys.stdout.write(json.dumps(reply, ensure_ascii=False) + "\n")
        sys.stdout.flush()
        if method == "shutdown":
            break


if __name__ == "__main__":
    main()
