import { useState } from "react";
import { ApiError, lotSizeApi, type NamedUnit } from "./api";
import { keyOf, t, useT, type MessageKey } from "./i18n";
import { num } from "./i18n/fmt";

/** The units allowed in a row (data.md §4.25: 1〜1,000,000 shares, a whole number). */
const MAX_SHARES = 1_000_000;

/** Who said the unit a run counted: a person's row, the table the build carries, or nobody (100 shares). */
const SOURCE_LABEL: Record<NamedUnit["source"], MessageKey> = { person: keyOf("units.source.person"), bundled: keyOf("units.source.bundled"), usual: keyOf("units.source.usual") };

/** The number typed, as whole shares; an error in words otherwise. */
export function sharesOf(text: string): { shares?: number; error?: string } {
  const typed = text.trim().replace(/[,，]/g, "").replace(/[０-９]/g, d => String.fromCharCode(d.charCodeAt(0) - 0xfee0));
  if (typed === "") return { error: t("units.err.empty") };
  if (!/^\d+$/.test(typed)) return { error: t("units.err.whole") };
  const shares = Number(typed);
  if (shares < 1 || shares > MAX_SHARES) return { error: t("units.err.range", { max: num(MAX_SHARES) }) };
  return { shares };
}

/** Why a save was refused, in words (the Service's message when it is the check of the rows). */
export function saveRefusal(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.status === 403) return t("units.err.lan");
    if (error.code === "DEMO_ACTIVE") return t("units.err.demo");
    if (error.code === "INVALID_LOT_SIZE") return error.message;
    return error.message;
  }
  return t("units.err.save");
}

/**
 * The trading unit each instrument the Strategy names was counted in (data.md §4.25), with a field to put in the right one on the spot
 * (user 2026-12-13: a CSV per instrument is too strict: a unit is needed only for the few named instruments that are not ordinary shares, such as
 * ETFs). A unit put in holds from the first day and is used by every later run; this result keeps the unit it counted.
 */
export function NamedUnits({ units, demo }: { units: NamedUnit[]; demo?: boolean }) {
  const t = useT();
  const [saved, setSaved] = useState<Record<string, number | null>>({});
  if (units.length === 0) return null;
  const changed = Object.keys(saved).length > 0;
  return <section className="named-units" aria-labelledby="named-units-heading">
    <h4 id="named-units-heading">{t("units.title")}</h4>
    <p className="muted">{t("units.lead")}</p>
    <table className="named-units-table">
      <thead><tr><th scope="col">{t("pos.col.instrument")}</th><th scope="col">{t("units.col.unit")}</th><th scope="col">{t("units.col.fix")}</th></tr></thead>
      <tbody>{units.map(u => <UnitRow key={u.code} unit={u} demo={demo} saved={saved[u.code]}
        onSaved={shares => setSaved(s => ({ ...s, [u.code]: shares }))} />)}</tbody>
    </table>
    {changed && <p className="strategy-stale" role="status">{t("units.fixed")}</p>}
  </section>;
}

function UnitRow({ unit, demo, saved, onSaved }: { unit: NamedUnit; demo?: boolean; saved?: number | null; onSaved: (shares: number | null) => void }) {
  const t = useT();
  const [text, setText] = useState("");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const save = async (shares: number | null) => {
    setBusy(true); setError(undefined);
    try {
      await lotSizeApi.save([{ code: unit.code, shares }]);
      setText("");
      onSaved(shares);
    } catch (e) {
      setError(saveRefusal(e));
    } finally {
      setBusy(false);
    }
  };
  const submit = () => {
    const read = sharesOf(text);
    if (read.error !== undefined) { setError(read.error); return; }
    void save(read.shares!);
  };
  const id = `named-unit-${unit.code}`;
  return <tr>
    <th scope="row">{unit.code}</th>
    <td>{t("pos.sharesN", { n: num(unit.shares) })}<span className="muted">{t("units.source", { v: t(SOURCE_LABEL[unit.source]) })}</span>
      {saved !== undefined && <div className="muted" role="status">{t("units.saved", { v: saved === null ? t("units.reset") : t("pos.sharesN", { n: num(saved) }) })}</div>}</td>
    <td>
      {demo ? <span className="muted">{t("units.demo")}</span> : <form className="named-unit-form" onSubmit={e => { e.preventDefault(); submit(); }}>
        <input id={id} aria-label={t("units.aria", { code: unit.code })} inputMode="numeric" size={8} placeholder={t("trial.lotsHint")} value={text} disabled={busy}
          aria-invalid={error ? true : undefined} aria-describedby={error ? `${id}-error` : undefined} onChange={e => setText(e.target.value)} />
        <span>{t("units.shares")}</span>
        <button type="submit" className="secondary" disabled={busy}>{t("units.save")}</button>
        {unit.source !== "usual" && <button type="button" className="secondary" disabled={busy} onClick={() => void save(null)}>{t("units.reset")}</button>}
      </form>}
      {error && <p id={`${id}-error`} className="error" role="alert">{error}</p>}
    </td>
  </tr>;
}
