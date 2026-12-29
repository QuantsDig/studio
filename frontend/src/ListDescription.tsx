import { plural, t, useLang } from "./i18n";

/**
 * A description in a list (Strategy, 分析指標, 部品): its first line whole, so rows can be compared without opening each, and the lines
 * after it in a fold (初見の感想 2026-12-10: a first line cut at 40 characters with "…" made the Strategies hard to tell apart).
 * `open` opens every fold of the list at once (the list's own toggle); each can still be opened alone.
 */
export function ListDescription({ text, open }: { text: string; open?: boolean }) {
  useLang();
  const lines = text.split("\n");
  const at = lines.findIndex(l => l.trim() !== "");
  if (at < 0) return <>—</>;
  const rest = lines.slice(at + 1).join("\n").trim();
  if (!rest) return <div className="list-description">{lines[at]}</div>;
  const count = rest.split("\n").filter(l => l.trim() !== "").length;
  // A new key when the list's toggle moves, so each fold follows it again.
  return <div className="list-description">
    <div>{lines[at]}</div>
    <details key={String(open)} className="list-description-more" open={open}>
      <summary>{plural(count, { one: t("es.more.one", { n: count }), other: t("es.more.other", { n: count }) })}</summary>
      <div className="strategy-description">{rest}</div>
    </details>
  </div>;
}
