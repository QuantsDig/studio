import { useEffect, useState } from "react";
import { partApi, type Part, type PartUse } from "./api";
import { Link } from "./nav";
import "./features.css";

/** What a `use` line reads, in words: the version it names and the one it resolves to now. */
export function useReading(u: PartUse): { written: string; now: string } {
  return {
    written: u.version === null ? "書いていない（最新を読む）" : `版${u.version}`,
    now: u.resolved_version === null ? "保存された版がありません" : `版${u.resolved_version}`,
  };
}

/** The parts the script `use`s: for each line the part, the alias, the version written and the one read now. Facts of the analysis; shows nothing without a `use` line. */
export function PartUses({ uses }: { uses: PartUse[] }) {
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
    <summary>使っている部品（{uses.length}件）</summary>
    <div className="asset-scroll"><table className="strategy-table">
      <thead><tr><th>別名</th><th>部品</th><th>書いた版</th><th>いま読む版</th></tr></thead>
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
    {floating && <details className="strategy-field-note"><summary>版を書いていない呼び出しについて</summary>
      <p className="muted">版を書かない <code>use</code> は、部品の最新の版（非表示でない版）を読みます。部品に新しい版を保存すると、この Strategy の動きも変わります。固定するには <code>use 部品@2(…)</code> のように版を書きます。</p></details>}
  </details>;
}

/** One line of fact for a screen that fixes a Strategy for good (an operation): the parts called without a version, and the version each reads now. Nothing when every `use` names its version. A fact, not a verdict. */
export function FloatingPartsNote({ uses }: { uses: PartUse[] }) {
  const seen = new Set<string>();
  const floating = uses.filter(u => u.version === null).filter(u => !seen.has(u.name) && seen.add(u.name));
  if (floating.length === 0) return null;
  return <p className="muted" role="note">部品 {floating.map(u => u.name).join("・")} を版を決めずに呼んでいます。部品を保存すると、この運用の動きも変わります。</p>;
}
