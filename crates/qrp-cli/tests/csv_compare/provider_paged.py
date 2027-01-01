"""Measurement copy of the local CSV sample (tests only; not the handed-out file).

Differs from provider.py in three ways, all for measuring a large CSV: no 1000-row cap, an answer is a page
of about PAGE rows (whole days) with a cursor, the last period given (one answer line may not pass 1 MiB), and the file is parsed once per process.
On `shutdown` it writes stats.json (rows parsed, rows given, bytes of the CSV, peak memory of this process).
No accounts, network, or order routes."""
import csv
import resource
import time
import json
import re
import sys
import uuid
from datetime import date, datetime, timezone
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROVIDER = dict(name="my_daily", version="0.1.0")
PROTOCOL = dict(min="0.1", max="0.2")
DATASET = "signal.d1"
INSTANCE = uuid.uuid4().hex
UTC = timezone.utc

def stamp(t):
    return t.astimezone(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")

START = stamp(datetime.now(UTC))
PAGE = 2000
STATS = dict(parsed=0, given=0, calls=0, csv_bytes=0, parse_s=0.0)
_CACHE = {}

def cached_rows():
    path = HERE / "data.csv"
    if "rows" not in _CACHE:
        t0 = time.perf_counter()
        _CACHE["rows"] = read_csv(path)
        STATS["parsed"] += len(_CACHE["rows"])
        STATS["csv_bytes"] += path.stat().st_size
        STATS["parse_s"] += time.perf_counter() - t0
    return _CACHE["rows"]

def write_stats():
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    (HERE / "stats.json").write_text(json.dumps(dict(STATS, peak_rss_kb=peak)), encoding="utf-8")

def read_csv(path):
    rows, seen = [], set()
    with path.open(encoding="utf-8-sig", newline="") as f:
        source = csv.DictReader(f, strict=True)
        if source.fieldnames != ["code", "date", "published_at", "value"]:
            raise ValueError("先頭行を code,date,published_at,value にしてください")
        for n, r in enumerate(source, 2):
            try:
                code, day, published, value = [r[k].strip() for k in source.fieldnames]
                if None in r or not re.fullmatch(r"[0-9][0-9A-Z][0-9][0-9A-Z]", code):
                    raise ValueError("4文字の銘柄コードと列数を確認")
                if date.fromisoformat(day).isoformat() != day:
                    raise ValueError("日付は YYYY-MM-DD")
                if not re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:Z|[+-]\d\d:\d\d)", published):
                    raise ValueError("公表日時は秒・時差まで必要です")
                at = stamp(datetime.fromisoformat(published.replace("Z", "+00:00")))
                if not re.fullmatch(r"-?(?:0|[1-9][0-9]{0,14})(?:\.[0-9]{1,12})?", value):
                    raise ValueError("値は整数15桁、小数12桁以内の数値。空欄は0に変換しません")
                key = (code, day, at)
                if key in seen:
                    raise ValueError("銘柄・日付・公表日時が重複しています")
                seen.add(key)
                rows.append(dict(entity=code, period=day, published_at=at, fields={"x": value}))
            except (ValueError, AttributeError, OverflowError) as e:
                raise ValueError(f"{n}行目　{e}") from None
    if not rows:
        raise ValueError("データ行がありません")
    return sorted(rows, key=lambda r: (r["published_at"], r["entity"], r["period"]))

def spec():
    series = dict(id=DATASET, shape="series", schema_version=1, title="手元の値",
        description="利用者が保存してよい銘柄別の数値。公表日時つき",
        entity=dict(kind="instrument", scheme="JP_CODE", **{"class":"EQUITY"}),
        period=dict(kind="date", zone="Asia/Tokyo", frequency="P1D"),
        fields=[dict(name="x", type="decimal", unit="1", description="CSVのvalue列")],
        publication=dict(stamped=True, availability="instant"),
        storage=dict(sealed=False), schedule=dict(daily=False), access="GRANTED",
        terms=dict(storable="YES"))
    return dict(provider=PROVIDER, protocol=PROTOCOL, kind="external", execution="API",
        connection=dict(always_on=False), limits=dict(session_idle_s=600), features={},
        markets={}, rules=dict(ruleset="RATE"), data=dict(datasets=[series]),
        terms=dict(compute_ok="UNKNOWN", storable="UNKNOWN", redistribute="NO", source=[]))

def serve():
    ready = False
    for line in sys.stdin:
        ident, method = None, None
        try:
            req = json.loads(line)
            ident, method, p = req["id"], req["method"], req.get("params") or {}
            if method == "hello":
                bounds = p["protocol"]
                lo, hi = [tuple(map(int, bounds[k].split("."))) for k in ("min","max")]
                v = min((0,2), hi)
                if v < max((0,1),lo):
                    raise KeyError("PROTOCOL_MISMATCH")
                ready = True
                out = dict(protocol="%d.%d" % v, provider=PROVIDER, epoch="e-"+INSTANCE,
                           instance=dict(id=INSTANCE,started_at=START), now=stamp(datetime.now(UTC)))
            elif not ready:
                raise ValueError("hello required")
            elif method == "spec":
                out = spec()
            elif method == "ping":
                out = {"at":stamp(datetime.now(UTC))}
            elif method == "shutdown":
                write_stats()
                out = {}
            elif method == "data.read":
                if p.get("dataset") != DATASET:
                    raise ValueError("dataset を確認してください")
                rows = cached_rows()
                now = stamp(datetime.now(UTC))
                chosen = [r for r in rows if
                    r["published_at"] <= now and
                    (p.get("entities") is None or r["entity"] in p["entities"]) and
                    (not p.get("period_from") or p["period_from"] <= r["period"]) and
                    (not p.get("period_to") or r["period"] < p["period_to"])]
                # The cursor is the last period of the page before: the next page is the periods after it
                # (whole days, until PAGE rows are held).
                chosen.sort(key=lambda r: (r["period"], r["published_at"], r["entity"]))
                after = p.get("cursor")
                if after:
                    chosen = [r for r in chosen if r["period"] > after]
                end = 0
                while end < len(chosen) and (end < PAGE or chosen[end]["period"] == chosen[end - 1]["period"]):
                    end += 1
                page = chosen[:end]
                more = end < len(chosen)
                STATS["calls"] += 1
                STATS["given"] += len(page)
                out = dict(rows=page, complete=not more, next_cursor=page[-1]["period"] if more else None)
            elif method in ("orders.place","orders.cancel","orders.amend"):
                raise KeyError("READ_ONLY_STAGE")
            elif method in ("subscribe","unsubscribe"):
                out = dict(granted=[],denied=[dict(topic=t.get("topic"),reason="NOT_SUPPORTED") for t in p.get("topics",[])])
            else:
                raise KeyError("METHOD_NOT_FOUND")
            reply = dict(id=ident,result=out)
        except (KeyError, TypeError, ValueError, AttributeError, csv.Error, OSError) as e:
            code = e.args[0] if isinstance(e,KeyError) and e.args[0] in ("PROTOCOL_MISMATCH","READ_ONLY_STAGE","METHOD_NOT_FOUND") else "INVALID_PARAMS"
            reply = dict(id=ident,error=dict(code=code,message="入力または要求を確認してください",retryable=False,needs_human=True))
            if code == "PROTOCOL_MISMATCH":
                reply["error"]["detail"] = {"provider": PROTOCOL}
        print(json.dumps(reply),flush=True)
        if method == "shutdown":
            break

def preview(path,day,threshold):
    cutoff = stamp(datetime.fromisoformat(day+"T18:00:00+09:00"))
    rows = read_csv(path)
    print(f"{day} 18時（日本時間） 当日分だけ / 値が{threshold}以上")
    codes = {r["entity"] for r in rows if r["period"] == day}
    if path == HERE / "data.csv" and day == "2026-03-02" and len(sys.argv)<=3:
        codes.update(["1301","1302","1303","1304"])
    if not codes:
        print("指定日の行がありません")
    for code in sorted(codes):
        group = [r for r in rows if r["entity"]==code and r["period"]==day]
        visible = [r for r in group if r["published_at"]<=cutoff]
        if visible:
            v = visible[-1]["fields"]["x"]
            print(code, v, "残る" if Decimal(v)>=threshold else "条件未満")
        else:
            print(code, "公表前" if group else "当日行なし")

if __name__=="__main__":
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    if len(sys.argv)==1:
        serve()
    elif sys.argv[1:] == ["--prepare"]:
        read_csv(HERE / "data.csv")
        manifest = dict(PROVIDER, protocol=PROTOCOL, hosts=[],
                        command=[sys.executable, "-I", "-B", str(HERE / "provider.py")])
        dest = HERE / "provider.json"
        try:
            with dest.open("x", encoding="utf-8") as out:
                json.dump(manifest, out, ensure_ascii=False, indent=2)
        except FileExistsError:
            sys.exit("provider.json は既にあります。上書きしていません")
        print("起動設定を作成しました。QDSで起動先を確認してください")
    elif sys.argv[1]=="--preview" and len(sys.argv) in (2,3,5):
        try:
            if len(sys.argv)<=3:
                limit = Decimal("10" if len(sys.argv)==2 else sys.argv[2])
                if not limit.is_finite():
                    raise ValueError("閾値は有限の数で指定してください")
                preview(HERE/"data.csv","2026-03-02",limit)
            else:
                limit = Decimal(sys.argv[4])
                if not limit.is_finite():
                    raise ValueError("閾値は有限の数で指定してください")
                preview(Path(sys.argv[2]),date.fromisoformat(sys.argv[3]).isoformat(),limit)
        except (ValueError, ArithmeticError, OSError, csv.Error) as e:
            sys.exit(str(e))
    else:
        sys.exit("python3 provider.py --preview [data.csv YYYY-MM-DD 10]")
