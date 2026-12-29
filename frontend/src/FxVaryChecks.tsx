import { numberText } from "./FxVaryTerrain";
import { t, useLang } from "./i18n";
import { num } from "./i18n/fmt";

/** A run's numbers over the stretches (qql.md 2.11c `roll.total`): `trades`・`sum_pips`・`sum_return`・`mean_*` (null without a trade). */
type Tally = { trades?: number | null; sum_pips?: number | null; sum_return?: number | null };
export type RollTotal = {
  steps: number; picked_steps: number; kept_steps: number; idle_steps: number; switches: number;
  chained: Tally; fixed: Tally; runs_median: Tally; best_run: Tally;
};
export type ChanceMax = { observed: number | null; chance_median: number | null; chance_p95: number | null; share_at_least: number | null };
/** The parts of an fx_trial_vary answer this shows: `roll` and `chance` (each only when the query asked for it). */
export type VaryChecksAnswer = { roll?: { total?: RollTotal }; chance?: { by?: string; draws?: number; block?: number; max?: ChanceMax } };

const percent = (v: number | null | undefined) => v === null || v === undefined ? "—" : `${(v * 100).toFixed(1)}%`;

/** One figure: the return, with the pips beside it when the rows have them (one pair). */
function TallyFigure({ tally, pips }: { tally: Tally; pips: boolean }) {
  return <dd>{numberText("sum_return", tally.sum_return)}{pips && <small> {numberText("sum_pips", tally.sum_pips)} pips</small>}<small className="muted">{t("vchk.trades", { n: tally.trades ?? "—" })}</small></dd>;
}

/**
 * Below the terrain: what choosing again on the days before each stretch gave (roll), against keeping the first choice, the runs'
 * median and the largest seen afterwards; and the largest the runs reach by chance on the same days drawn again (chance).
 * Numbers only: no word says which is good.
 */
export function VaryChecks({ answer, pips }: { answer: VaryChecksAnswer; pips: boolean }) {
  useLang();
  const roll = answer.roll?.total, chance = answer.chance?.max, by = answer.chance?.by ?? "sum_pips";
  if (!roll && !chance) return null;
  return <div className="fx-vary-checks">
    {roll && <section className="fx-vary-spread" aria-label={t("vchk.roll.aria")}>
      <p className="muted">{t("vchk.roll.note", { steps: roll.steps, picked: roll.picked_steps, kept: roll.kept_steps, idle: roll.idle_steps, switches: roll.switches })}</p>
      <dl>
        <div><dt>{t("vchk.roll.chained")}</dt><TallyFigure tally={roll.chained} pips={pips} /></div>
        <div><dt>{t("vchk.roll.fixed")}</dt><TallyFigure tally={roll.fixed} pips={pips} /></div>
        <div><dt>{t("vchk.roll.median")}</dt><TallyFigure tally={roll.runs_median} pips={pips} /></div>
        <div><dt>{t("vchk.roll.best")}</dt><TallyFigure tally={roll.best_run} pips={pips} /></div>
      </dl>
    </section>}
    {chance && <section className="fx-vary-spread" aria-label={t("vchk.chance.aria")}>
      <p className="muted">{t("vchk.chance.note", { block: answer.chance?.block ?? 5, draws: num(answer.chance?.draws ?? 0) })}</p>
      <dl>
        <div><dt>{t("vchk.chance.observed")}</dt><dd>{numberText(by, chance.observed)}</dd></div>
        <div><dt>{t("vchk.chance.median")}</dt><dd>{numberText(by, chance.chance_median)}</dd></div>
        <div><dt>{t("vchk.chance.p95")}</dt><dd>{numberText(by, chance.chance_p95)}</dd></div>
        <div><dt>{t("vchk.chance.share")}</dt><dd>{percent(chance.share_at_least)}</dd></div>
      </dl>
    </section>}
  </div>;
}
