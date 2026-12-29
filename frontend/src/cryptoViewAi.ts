// What the AI beside the crypto screen is told of it (its page view and the actions it may take). Japanese in both languages, as
// previewForAi.ts and fxViewAi.ts are: it is the AI's text, not the screen's, so it is not in the dictionary.

export const CRYPTO_AI = {
  price: "取引の値(BID・ASK なし)",
  barsMadeFrom: "この機械が受け取った市場の取引から作った秒の足(取引所の足ではない。取りこぼしや重複を含むことがある)",
  unit: "円(1単位あたり)",
  lastYear: "直近1年",
  newest: (n: number) => `新しい${n.toLocaleString()}回`,
  setFrameSeconds: "足の長さを変える(auto は見ている範囲に合わせる。秒の足は、この機械が受け取った市場の取引から作る足で、取引所の足ではない)",
  setFrame: "足の長さを変える(auto は見ている範囲に合わせる)",
  frameError: "frame は auto か足の id(m1・m5・h1 など)",
  setRange: "見る期間を、最後の足までのこの長さにする",
  rangeError: (names: string[]) => `range は ${names.join("・")}`,
  overlayTrial: "この銘柄で、ペアを決めない Strategy の直近1年の試算をチャートに重ね、結果を待つ(空の文字で外す)。スプレッドと持ち越しの費用はどちらも仮定で、必ず入れる(決まった値は無い)。合図の結び付けは変えない",
  strategyId: "Strategy の id",
  spread: "スプレッド(bps、仮定)。外す時は要らない",
  carry: "持ち越しの費用(bps/日、仮定)。外す時は要らない",
  notChoice: "この銘柄に重ねられる Strategy(ペアを決めないもの)の id ではありません",
  costsError: "spread_bps と carry_bps_per_day を、0 以上の数で入れてください(どちらも仮定で、決まった値はありません)",
};
