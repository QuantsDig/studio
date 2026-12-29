/**
 * データ設定「リアルタイムの足」(the user, 2026-12-06 13:25; 12-06): apart from the pairs chosen
 * (為替の対象ペア), the bars made from the live rates of every pair, with nothing to set. Only says what they are for.
 */
export default function FxKeepOverview() {
  return <section className="setup-basics fx-keep" id="setup-fx-live" aria-label="リアルタイムの足">
    <div>
      <span>リアルタイムの足（仮の足） <strong>全14ペア・自動（対象ペア以外も）</strong></span>
      <small>gmo-fx につないでいる間、届いたレートから14ペア全部の仮の1分足を自動で作ります（ペアは選びません）。公式の1分足が届くまでの間をチャートでつなぐためのもので、取り込むと公式の値に替わります。対象ペアでないペアの分は10日で消えます。</small>
      <small className="muted">試算と成績のもとになるのは、上の「為替の対象ペア」で取り込む公式の1分足だけです。設定はありません。</small>
    </div>
  </section>;
}
