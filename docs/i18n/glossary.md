# 用語表(日→英、案)

画面・取説・仕様の英語をそろえる表。**状態は全部「案」**(2026-12-27 に起こした)。翻訳を足す時は、ここの語に合わせ、無い語は先に足す。市場・会計の語は誤訳の害が大きいので、確定する前に、市場・会計に詳しい人の目を通す(未実施)。

| 日本語 | 英語(案) | 備考 |
|---|---|---|
| 足(ローソク足) | bar(candle) | データの単位は bar、図の見た目は candle |
| 分足・秒の足 | minute bars・second bars | 「1分足」は 1-minute bars。秒の足は約定から作る足で取引所の足ではない |
| 約定 | trade(自分の注文なら fill) | 相場に出た取引は trade、自分の注文が成立したのは fill |
| 注文 | order | |
| 建玉 | open position | 「ポジション」と言い換えない |
| 決済 | close(受け渡し・精算は settlement) | 取引を閉じる意味は close。settlement は受け渡し・精算だけに使い、損益の確定は realized P&L |
| 損益 | profit and loss(P&L) | |
| 勝ち・負け | win・loss | 色の決まり(勝ち青・負け橙)は言葉と別 |
| 試算 | backtest | 実際にはまだ起きていない過去の売買を数える意味。画面では trial run と言い換えない |
| 確かめる期間 | validation period | 探した期間 = search period と分けて言う。手引きと最初に出る所で、一度だけ (out-of-sample)・(in-sample) を添える |
| 値を振る | parameter sweep | |
| 合成データ | synthetic data | 実在の値ではない。「サンプル」「ダミー」と言い換えない |
| 実データ | real data | |
| 取り込み | ingestion(動作は ingest) | 「取得」= fetch |
| 板 | order book | |
| 気配(売り気配・買い気配・その組) | ask・bid・quote | 売り気配 = ask、買い気配 = bid、その組は quote |
| スプレッド | spread | bid と ask の差 |
| ティック | tick | 利用者向けの文は「レート」と書かない(日本語側の決まり) |
| 買い・売り | buy・sell | 約定の「取った側」は taker side |
| 通貨ペア | currency pair | |
| 暗号資産 | Crypto(見出し)・crypto assets(文の中) | |
| 通り数(値を振る・ベンチ) | variants | ベンチのページと共通 |
| 日本時間 | Japan time(JST) | 画面の時刻は日本時間 |
| 取説 | handbook | |
| 取得・取得計画・日次取得 | fetch・fetch plan・daily fetch | 提供元からデータを持ってくること。ingest(取り込み)とは分ける |
| 中断・再開(取得の) | interrupt・resume | 止めた取得の続きから取る操作は resume |
| 派生store | derived store | |
| Strategy | Strategy | そのまま。定義を保存する単位 |
| 分析指標 | indicator | |
| 部品 | building block | |
| 運用(Strategy を動かしている1件) | deployment | 一覧は Deployments。ペーパーと本番は paper deployment・live deployment。operation は使わない |
| 口座 | account | |
| 円(金額) | ¥ を数の前に付ける(¥1,000) | 表の見出しなど単位だけを言う所は JPY。日本語は「1,000円」のまま |
| 買付対象・購入候補 | buy target・buy candidate | 資格(適格)を満たした銘柄が buy target、スコアが閾値以上の物が buy candidate |
| 保有上限 | holding limit | 同時に持つ銘柄数の上限 |
| 信用の買い建て | margin long | 売り建て(空売り)は画面にない |

## DSL の Help(関数・フィールドの説明)の英語で使う語(2026-12-28、旧Issue 2242、案)
`crates/qrp-feature/src/help_en.rs` の冒頭にも同じ決まりを書いた。

| 日本語 | 英語(案) | 備考 |
|---|---|---|
| 観測 | observation | その銘柄のその日の値1つ。値が無い日は数えない |
| 窓・完全窓 | window・full window | 完全窓=window 個の観測がそろった窓 |
| 分からない(不明) | unknown | 式が値を出せない状態(欠け・0で割ったなど。Help の「理由」に一覧) |
| 母集団 | universe | その日の市場全体の関数(rank・sum など)が見る銘柄の集まり |
| 市場の値 | market-wide value | 全銘柄に同じ値 |
| 点演算 | point-wise | 日ごとに同じ式を当てる |
| 判断日 | decision day | |
| 業種 | sector | |
| 制度信用・一般信用 | standardized margin・negotiable margin | 画面の英語に日本語を括弧で添える(例: negotiable margin [一般信用]) |
| 売り残・買い残(信用) | short balance・long balance | |
| 決算短信 | earnings release | |
| 営業利益・当期純利益 | operating profit・net profit | 【未確認】会計に詳しい人の確認が要る |
| 自己資本・総資産 | equity (自己資本)・total assets | 純資産(net assets)とは別。J-Quants の ShEq(親会社の所有者に帰属する自己資本)で、控除の式は書かない(日本基準と IFRS で項目が違う)。会計の専門家の確認は未実施 |
| 特別注意銘柄 | securities on special alert | JPX 英語頁の表記(Securities on Special Alert) |
| 日々公表銘柄 | issue(s) subject to daily publication | JPX 英語頁の表記(Issues Subject to Daily Publication) |
| 貸借銘柄 | issue selected for loan margin trading | JPX の一覧の見出し(Issues Selected for Loan Margin Trading)。制度信用の銘柄の一部 |
| 1株当たり純資産 | net assets per share (book value per share) | |

