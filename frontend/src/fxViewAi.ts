// What the AI beside the currency screen is told of it (its page view and the actions it may take). Japanese in both languages, as
// previewForAi.ts is: it is the AI's text, not the screen's, so it is not in the dictionary.

export const FX_AI = {
  secondsMadeFrom: "この機械が受け取ったレートから作った秒の足(取引所の足ではない。受け取れなかった間の動きは入らない)",
  setFrameSeconds: "足の長さを変える(auto は見ている範囲に合わせる。秒の足は、この機械が受け取ったレートから作る足で、取引所の足ではない)",
  setFrame: "足の長さを変える(auto は見ている範囲に合わせる)",
  setRange: "見る期間を、最後の足までのこの長さにする",
  overlayTrial: "このペアのFX Strategyの直近1年の試算をチャートに重ね、結果を待つ(空の文字で外す)。合図の結び付けは変えない",
  strategyId: "Strategy の id",
  frameError: (ids: string[]) => `frame は auto か ${ids.join("・")}`,
  rangeError: (names: string[]) => `range は ${names.join("・")}`,
};
