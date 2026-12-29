import type { ESides as Sides, ETail } from "./api";
import { t, t as say, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import { Term, TERM } from "./Term";

/** A sum of E − 1 (or 1 − E) over instruments, in % of one instrument's money: +1,230% is 12.3 instruments' money. */
export const sidePercent = (v: number | null | undefined, sign: "+" | "−" | "" = "") => {
  if (v === null || v === undefined || !Number.isFinite(v)) return "—";
  const p = Math.abs(v) * 100;
  const text = num(p, { maximumFractionDigits: p < 10 ? 1 : 0 });
  return `${p === 0 ? "" : sign}${text}%`;
};
/** A difference (gains − losses) in the same %, signed by itself. */
export const netPercent = (v: number | null | undefined) =>
  v === null || v === undefined || !Number.isFinite(v) ? "—" : sidePercent(v, v > 0 ? "+" : v < 0 ? "−" : "");
const times = (v: number) => `×${v >= 2.5 ? v.toFixed(0) : v.toFixed(2)}`;
const ratio = (v: number | null | undefined) => v === null || v === undefined || !Number.isFinite(v) ? "—" : t("sides.ratio", { n: v.toFixed(2) });
const count = (v: number | null | undefined) => v === null || v === undefined ? "—" : num(v);
const signedCount = (v: number) => `${v > 0 ? "+" : v < 0 ? "−" : ""}${Math.abs(v)}`;

/**
 * 勝ち側と負け側 (qql.md 2.8 「e の両側の数字」): the instruments that ended above 1 and those below 1, each weighed by how far
 * (E − 1, 1 − E), so which side weighs more reads at once beside the histogram, where the far bars are few and short. A split
 * bar of the two sums, the sums of the largest, and the tails from the outside in (×3 or more beside ⅓ or less, …) as a bar
 * each way. The big ones pull the figures as they are (none left out); numbers only, nothing called good.
 */
export function ESides({ sides }: { sides: Sides }) {
  useLang();
  const { gains, losses } = sides;
  if (!gains || !losses) return null;
  const g = gains.sum ?? 0, l = losses.sum ?? 0;
  const whole = g + l;
  // Outside in: the largest sizes first.
  const tails = [...(sides.tails ?? [])].sort((a, b) => b.times - a.times);
  const most = Math.max(1e-12, ...tails.flatMap(t => [t.gains.sum ?? 0, t.losses.sum ?? 0]));
  return <section className="e-sides" aria-label={t("sides.aria")}>
    <p className="e-sides-head">
      <span className="win">{tn("sides.gains", { n: <strong>{count(gains.instruments)}</strong>, sum: <strong>{sidePercent(g, "+")}</strong> })}</span>
      <span className="loss">{tn("sides.losses", { n: <strong>{count(losses.instruments)}</strong>, sum: <strong>{sidePercent(l, "−")}</strong> })}</span>
      <span>{t("sides.net")} <strong>{netPercent(sides.net)}</strong></span>
      <span>{t("sides.gainToLoss")} <strong>{ratio(sides.gain_to_loss)}</strong></span>
      <Term name={TERM.sides} />
    </p>
    {whole > 0 && <div className="e-sides-split" role="img"
      aria-label={t("sides.splitAria", { loss: sidePercent(l, "−"), gain: sidePercent(g, "+") })}>
      <i className="e-sides-loss" style={{ width: `${(l / whole) * 100}%` }} />
      <i className="e-sides-win" style={{ width: `${(g / whole) * 100}%` }} />
    </div>}
    <p className="muted e-sides-note">{t("sides.note")}</p>
    <div className="table-scroll"><table className="strategy-table e-sides-top">
      <thead><tr><th></th><th>{t("sides.top1")}</th><th>{t("sides.top5")}</th><th>{t("sides.top10")}</th><th>{t("sides.all")}</th><th>{t("sides.effectiveHead")}</th></tr></thead>
      <tbody>
        <tr><th scope="row" className="win">{t("sides.gainSide")}</th><td>{sidePercent(gains.top_1_sum, "+")}</td><td>{sidePercent(gains.top_5_sum, "+")}</td><td>{sidePercent(gains.top_10_sum, "+")}</td><td>{sidePercent(g, "+")}</td><td>{effective(gains.effective)}</td></tr>
        <tr><th scope="row" className="loss">{t("sides.lossSide")}</th><td>{sidePercent(losses.top_1_sum, "−")}</td><td>{sidePercent(losses.top_5_sum, "−")}</td><td>{sidePercent(losses.top_10_sum, "−")}</td><td>{sidePercent(l, "−")}</td><td>{effective(losses.effective)}</td></tr>
      </tbody>
    </table></div>
    {tails.length > 0 && <>
      <p className="muted e-sides-note">{t("sides.tailsNote")}</p>
      <ol className="e-sides-tails" aria-label={t("sides.tailsAria")}>
        {tails.map(t => <TailRow key={t.times} t={t} most={most} />)}
      </ol>
    </>}
  </section>;
}

const effective = (v: number | null | undefined) => v === null || v === undefined || !Number.isFinite(v) ? "—" : t("sides.effective", { n: v.toFixed(1) });

function TailRow({ t, most }: { t: ETail; most: number }) {
  useLang();
  const l = t.losses.sum ?? 0, g = t.gains.sum ?? 0;
  return <li title={say("sides.tail.title", { low: times(1 / t.times), lowN: t.losses.instruments, lowSum: sidePercent(l, "−"), high: times(t.times), highN: t.gains.instruments, highSum: sidePercent(g, "+"), diffN: signedCount(t.net_instruments), net: netPercent(t.net) })}>
    <span className="e-sides-count loss">{t.losses.instruments}<small>{say("sides.tail.sum", { sum: sidePercent(l, "−") })}</small></span>
    <span className="e-sides-bar e-sides-left"><i style={{ width: `${(l / most) * 100}%` }} /></span>
    <span className="e-sides-at">{times(1 / t.times)}｜{times(t.times)}</span>
    <span className="e-sides-bar e-sides-right"><i style={{ width: `${(g / most) * 100}%` }} /></span>
    <span className="e-sides-count win">{t.gains.instruments}<small>{say("sides.tail.sum", { sum: sidePercent(g, "+") })}</small></span>
    <span className="e-sides-net muted">{say("sides.tail.net", { n: signedCount(t.net_instruments), net: netPercent(t.net) })}</span>
  </li>;
}
