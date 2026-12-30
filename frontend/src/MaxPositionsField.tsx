import type { useRunConditions } from "./previewSupport";
import { Term, TERM } from "./Term";
import { FieldHint } from "./RunFormParts";
import { useT } from "./i18n";

/**
 * The holding-limit input of a run's conditions: required when nothing gives it a value (a version that never had one, a first run); an empty field is then a stated "no limit".
 * No sentence under it: the field is the height of the others, and the press that states "no limit" sits on the label's line while the field is unanswered
 * (a note that came and went, or ran to three lines, moved the fields beside it). The button is beside the label, not inside it: a button inside a label would take the label for itself.
 */
/**
 * `hint`: the example line under the field, for the run forms (運用・練習を始める), whose fields start at the top; the trial's
 * conditions, whose fields end at the bottom, keep it off as above.
 */
export function MaxPositionsField({ basis, hint = false }: { basis: ReturnType<typeof useRunConditions>; hint?: boolean }) {
  const t = useT();
  return <div className="max-positions-field">
    <label>{t("maxpos.label")}<Term name={TERM.maxPositions} />
      <input aria-label={t("maxpos.label")} data-trial-field="max" inputMode="numeric" placeholder={basis.maxAnswered ? t("maxpos.hintAnswered") : t("maxpos.hintRequired")}
        value={basis.maxPositions} onChange={e => basis.setMaxPositions(e.target.value)} />
      {hint && <FieldHint>{t("maxpos.example")}</FieldHint>}
    </label>
    {!basis.maxAnswered && <button type="button" className="link tap-link" onClick={() => basis.setMaxPositions("")}>{t("maxpos.none")}</button>}
  </div>;
}
