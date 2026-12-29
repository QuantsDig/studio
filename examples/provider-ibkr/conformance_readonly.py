#!/usr/bin/env python3
"""読み取りのみのプロバイダ用に、適合検査(../provider-mock/conformance.py)から読み取りで成り立つ項目だけを実行する。

実行しない項目(書き込みか、書き込みを起こす手段が要る): 3 冪等と拒否、5 約定、6 時間切れ、8 通知。
  * 3・6 は orders.place を送る。このプロバイダは MARKET×OPEN を出さず、実際に注文を作るので、読み取りの検査には含めない
    (発注・冪等・取消は tests/paper_gateway.rs がペーパーで通す)。
  * 5 は約定を起こす手段(--mock)が要る。fills.list の形は実機で約定が出たあとに別途確かめる。
  * 8 は mock のシナリオ(x-mock.*)が要る。session 通知の epoch・seq は Gateway の切断で別途確かめる。
実口座には、読み取り(残高・保有・注文一覧)の問い合わせが行く。**ペーパーのGatewayに限る**(ライブはユーザーの明示承認のあと)。

使い方(Gateway がログイン済みのとき):
    python3 conformance_readonly.py -- target/release/qrp-provider-ibkr --port 4002
"""

import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("conformance", os.path.join(HERE, "..", "provider-mock", "conformance.py"))
conformance = importlib.util.module_from_spec(spec)
spec.loader.exec_module(conformance)

KEEP = {
    "1 hello(版の交換と PROTOCOL_MISMATCH)",
    "2 spec(必須の欄・三値・error の形)",
    "4 段階(段階1の書き込みは READ_ONLY_STAGE)",
    "9 値の形(10進の文字列・UTCのRFC 3339)",
    "7+10 終了(EOF)と標準出力・標準エラー",
}


def main(argv):
    args = argv[1:]
    if args and args[0] == "--":
        args = args[1:]
    if not args:
        print(__doc__)
        return 2
    failed = 0
    for name, check in conformance.CHECKS:
        if name not in KEEP:
            print("SKIP  %s  (読み取りのみのプロバイダには当てはまらない)" % name)
            continue
        try:
            check(args, False)
            print("PASS  " + name)
        except (AssertionError, KeyError, TypeError) as error:
            failed += 1
            print("FAIL  %s\n      %s: %s" % (name, type(error).__name__, error))
    print("\n%s" % ("適合: 落ちた検査 %d 件" % failed if failed else "適合: 落ちた検査なし"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
