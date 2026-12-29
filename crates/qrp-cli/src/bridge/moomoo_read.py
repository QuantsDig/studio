# 読み取り専用: moomoo OpenD(GUI版)から買付余力と保有を読む。注文・ロック解除はしない。
# 標準出力の最後の行に JSON を1つ返す。列名は moomoo-api の戻り値のもので、未確認の列は raw に残す。
import json
import sys

args = json.loads(sys.stdin.read())


def done(value):
    print(json.dumps(value, ensure_ascii=False, default=str))
    sys.exit(0)


try:
    import moomoo as mm
except ImportError:
    done({"ok": False, "code": "MOOMOO_API_MISSING", "message": "python の moomoo-api が入っていません(pip install moomoo-api)"})

trd = None
try:
    trd = mm.OpenSecTradeContext(filter_trdmarket=mm.TrdMarket.JP, host=args["host"], port=args["port"])
    ret, accs = trd.get_acc_list()
    if ret != mm.RET_OK:
        done({"ok": False, "code": "ACC_LIST", "message": str(accs)})
    real = accs[accs["trd_env"] == mm.TrdEnv.REAL]
    if args.get("acc_id"):
        real = real[real["acc_id"] == args["acc_id"]]
    if len(real) != 1:
        ids = ", ".join(str(i) for i in real["acc_id"].tolist())
        done({"ok": False, "code": "ACCOUNT_AMBIGUOUS",
              "message": f"REAL口座が{len(real)}件あります(acc_id: {ids})。口座の登録で moomoo の acc_id を指定してください"})
    acc_id = int(real.iloc[0]["acc_id"])
    ret, info = trd.accinfo_query(trd_env=mm.TrdEnv.REAL, acc_id=acc_id, currency=mm.Currency.JPY)
    if ret != mm.RET_OK:
        done({"ok": False, "code": "ACCINFO", "message": str(info)})
    ret, pos = trd.position_list_query(trd_env=mm.TrdEnv.REAL, acc_id=acc_id)
    if ret != mm.RET_OK:
        done({"ok": False, "code": "POSITIONS", "message": str(pos)})
    row = info.iloc[0].to_dict()
    holdings = [
        {"code": str(r["code"]), "shares": int(r["qty"])} for _, r in pos.iterrows() if int(r["qty"]) > 0
    ]
    done({"ok": True, "acc_id": acc_id, "power": row.get("power"), "cash": row.get("cash"), "holdings": holdings, "raw": row})
except Exception as e:  # 接続できない等
    done({"ok": False, "code": "CONNECT", "message": str(e)})
finally:
    if trd is not None:
        trd.close()
