import { useMemo, useState } from "react";
import { Candles, clampSpan, useBars } from "./FxView";
import { DAY, HOUR, tradeMarks, type FrameId } from "./fxViewLogic";
import type { Overlay } from "./indicators";

const NO_OVERLAY: Overlay = {};

/**
 * Where a trial bought and sold, over the pair's bars (オーナー 2026-12-22, the demo walked on the usual screens: a number changed and
 * tried again, the places that moved could not be seen): the same chart and marks as the currency screen's 「試算を重ねる」, for a trial
 * that is not kept (no run id: the editor's trial before saving, the synthetic data's), whose days cannot be opened one by one.
 * The marks are the trades the trial sent (the newest ones when it sent a part). Moves with the wheel, a drag or a pinch.
 */
export function FxTrialPlaces({ pair, frame, pip, columns, rows, held, truncated }: {
  pair: string; frame: string; pip: number; columns: string[]; rows: unknown[][];
  held: { first_day: string; last_day: string }; truncated: boolean;
}) {
  const marks = useMemo(() => tradeMarks(columns, rows), [columns, rows]);
  const first = Date.parse(held.first_day), end = Date.parse(held.last_day) + DAY;
  const bounds = useMemo(() => ({ end, first, widest: end - first + DAY, minSpan: 6 * HOUR, pad: HOUR }), [end, first]);
  // Opens on the last three days of the trades (or of the bars, with no trade).
  const last = marks.at(-1)?.exit ?? marks.at(-1)?.entry ?? end;
  const [span, setSpanNow] = useState(() => clampSpan(Math.min(last, end) - 3 * DAY, Math.min(last, end) + 2 * HOUR, bounds));
  const setSpan = (s: { from: number; to: number }) => setSpanNow(clampSpan(s.from, s.to, bounds));
  const f = frame as FrameId;
  const { kept, keptFrame, version, error } = useBars(pair, f, span, first, end);
  if (!Number.isFinite(first) || !Number.isFinite(end)) return null;
  return <section className="fx-trial-places" aria-label="売買の場所">
    <h2>売買の場所</h2>
    <p className="muted">試算の売買を足の上に描いています。三角が建てた所（上向きは買い、下向きは売り）、丸が決済した所で、間の点線は勝った取引が青、負けた取引がオレンジです。{truncated ? `印は、送られた${marks.length.toLocaleString()}回の分です。` : ""}ホイール・ドラッグ・ピンチで動かせます。</p>
    {error ? <p role="alert" className="fx-view-note">{error}</p>
      : <Candles kept={kept} version={version} side="mid" span={span} setSpan={setSpan} pip={pip} frame={keptFrame} first={first} end={end}
        overlay={NO_OVERLAY} trial={{ marks, frame: f }} label="試算の売買の場所" onDraw={() => {}} />}
  </section>;
}
