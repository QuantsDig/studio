import { useEffect, useState } from "react";
import { partApi, type Part, type PartUse } from "./api";
import { Link } from "./nav";
import { t as say, useT } from "./i18n";
import { tn } from "./i18n/nodes";
import "./features.css";

/** What a `use` line reads, in words: the version it names and the one it resolves to now. */
export function useReading(u: PartUse): { written: string; now: string } {
  return {
    written: u.version === null ? say("part.uses.unwritten") : say("part.ver", { n: u.version }),
    now: u.resolved_version === null ? say("part.uses.noSaved") : say("part.ver", { n: u.resolved_version }),
  };
}

/** The parts the script `use`s: for each line the part, the alias, the version written and the one read now. Facts of the analysis; shows nothing without a `use` line. */
export function PartUses({ uses }: { uses: PartUse[] }) {
  const t = useT();
  const [parts, setParts] = useState<Part[]>();
  useEffect(() => {
    if (uses.length === 0) return;
    let active = true;
    partApi.list().then(v => { if (active) setParts(v.parts); }, () => {});
    return () => { active = false; };
  }, [uses.length === 0]);
  if (uses.length === 0) return null;
  const floating = uses.some(u => u.version === null);
  return <details className="feature-calls part-uses" open>
    <summary>{t("part.uses.summary", { n: uses.length })}</summary>
    <div className="asset-scroll"><table className="strategy-table">
      <thead><tr><th>{t("part.uses.alias")}</th><th>{t("part.uses.part")}</th><th>{t("part.uses.written")}</th><th>{t("part.uses.now")}</th></tr></thead>
      <tbody>{uses.map((u, i) => {
        const part = parts?.find(p => p.versions.some(v => v.name === u.name));
        const reading = useReading(u);
        return <tr key={`${u.span.start}-${i}`}>
          <td><code>{u.prefix}</code></td>
          <td>{part ? <Link href={`/parts/${encodeURIComponent(part.part_id)}${u.resolved_version ? `/${u.resolved_version}` : ""}`}>{u.name}</Link> : u.name}</td>
          <td>{reading.written}</td>
          <td>{reading.now}</td>
        </tr>;
      })}</tbody>
    </table></div>
    {floating && <details className="strategy-field-note"><summary>{t("part.uses.float.summary")}</summary>
      <p className="muted">{tn("part.uses.float.body", { use: <code>use</code>, ex: <code>{t("part.uses.example")}</code> })}</p></details>}
  </details>;
}

/** One line of fact for a screen that fixes a Strategy for good (an operation): the parts called without a version, and the version each reads now. Nothing when every `use` names its version. A fact, not a verdict. */
export function FloatingPartsNote({ uses }: { uses: PartUse[] }) {
  const t = useT();
  const seen = new Set<string>();
  const floating = uses.filter(u => u.version === null).filter(u => !seen.has(u.name) && seen.add(u.name));
  if (floating.length === 0) return null;
  return <p className="muted" role="note">{t("part.uses.floating", { names: floating.map(u => u.name).join(t("part.sep")) })}</p>;
}
