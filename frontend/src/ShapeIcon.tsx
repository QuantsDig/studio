import type { PracticeShape } from "./api";
import { percent } from "./strategyLabels";

/** The bar sizes drawn, long to short (left to right). */
const FRAMES = [
  { key: "m", label: "20日足" },
  { key: "f", label: "5日足" },
  { key: "d", label: "日足" },
] as const;

const BAR = 5;
const GAP = 2;
const BOX = 3 * BAR + 2 * GAP + 6;
const BOX_GAP = 5;
const MID = 19;
const STEP = 5;
const WIDTH = 3 * BOX + 2 * BOX_GAP;
const HEIGHT = 2 * MID;

/** A level as text: "+2", "0", "-3". */
export const levelText = (level: number) => (level > 0 ? `+${level}` : level < 0 ? `−${-level}` : "0");

/** The text a screen reader and the hover title read. */
export function shapeText(shape: PracticeShape): string {
  const frames = FRAMES.map(f => `${f.label} ${shape[f.key].map(levelText).join(" ")}`).join("、");
  return `値動きの形（古い順）: ${frames}。ストップ幅 ${percent(shape.stop_width)}`;
}

/**
 * The recent moves of a candidate as one icon (docs/spec/practice.md §5.3): a box per bar size
 * (20-day, 5-day, daily from the left), three bars in each, oldest first. A bar rises above the
 * center line for a rise and drops below it for a fall, by the level 0 to 3; a rise is filled
 * and a fall is hollow, so the direction does not rest on colour.
 */
export default function ShapeIcon({ shape }: { shape: PracticeShape | null }) {
  if (!shape) {
    return <span className="practice-shape practice-shape-unknown" role="img" aria-label="値動きの形: 不明（履歴が足りないか、ストップ幅が決まりません）">
      <svg width={WIDTH} height={HEIGHT} aria-hidden="true">
        {FRAMES.map((_, i) => <rect key={i} x={i * (BOX + BOX_GAP) + 0.5} y={0.5} width={BOX - 1} height={HEIGHT - 1} rx={3} className="practice-shape-box practice-shape-dashed" />)}
      </svg>
      <small className="muted">不明</small>
    </span>;
  }
  return <span className="practice-shape" role="img" aria-label={shapeText(shape)}>
    <svg width={WIDTH} height={HEIGHT} aria-hidden="true">
      <title>{shapeText(shape)}</title>
      {FRAMES.map((f, i) => {
        const left = i * (BOX + BOX_GAP);
        return <g key={f.key}>
          <rect x={left + 0.5} y={0.5} width={BOX - 1} height={HEIGHT - 1} rx={3} className="practice-shape-box" />
          <line x1={left + 2} x2={left + BOX - 2} y1={MID} y2={MID} className="practice-shape-mid" />
          {shape[f.key].map((level, k) => {
            const x = left + 3 + k * (BAR + GAP);
            // Level 0 is a flat tick on the center line; 1 to 3 grow by STEP.
            const size = level === 0 ? 1.5 : Math.abs(level) * STEP;
            const y = level >= 0 ? MID - size : MID;
            return <rect key={k} x={x} y={level === 0 ? MID - 0.75 : y} width={BAR} height={size} className={level < 0 ? "practice-shape-fall" : "practice-shape-rise"} />;
          })}
        </g>;
      })}
    </svg>
    <small className="muted practice-shape-text">{FRAMES.map(f => `${f.label} ${shape[f.key].map(levelText).join(" ")}`).join("　")}（幅 {percent(shape.stop_width)}）</small>
  </span>;
}

/** The legend of the icon, as plain text for a details block. */
export function ShapeHelp() {
  return <details className="practice-aside">
    <summary>値動きの形の見方</summary>
    <p className="muted">候補ごとの小さな図は、判断日までの値動きの形です。左から20日足・5日足・日足の3つの枠で、それぞれ古い順に3本の足が並びます（20日足は60営業日、5日足は15営業日、日足は3営業日ぶん。重なりません）。上に伸びる塗りの棒が上げ、下に伸びる白抜きの棒が下げです。長さは0〜3の4段階で、その足の変化率をストップ幅で割って決めます（長い足ほど大きく動くので、5日足は幅を√5倍、20日足は√20倍にして割ります）。</p>
    <ul className="muted">
      <li>0：ストップ幅の0.25倍未満（ほぼ横ばい。中央の短い線）</li>
      <li>±1：0.25倍以上0.5倍未満　±2：0.5倍以上1倍未満　±3：1倍以上</li>
      <li>ストップ幅：判断日の終値 ÷ 直近10営業日の安値の最小 − 1（分割調整後）。終値がその安値と同じ（幅が0）か、履歴が足りないときは「不明」です。</li>
    </ul>
    <p className="muted">判断日までの値だけで作ります。これは形の目安で、買って上がるかどうかの見込みではありません。</p>
  </details>;
}
