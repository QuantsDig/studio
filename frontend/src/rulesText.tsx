import type { ReactNode } from "react";

/** The labels of the ledger's sentences (known-limits.md): what the sentence rests on. */
const LABELS: Record<string, string> = { "【事実】": "fact", "【推測】": "guess", "【未確認】": "unknown" };

/**
 * A sentence of the ledger as written. Only the form is read: `**bold**` and `` `code` `` are
 * drawn, a `[text](target)` shows its text (the target is a file of the repository or the shared
 * folder, which the screen can not open), and each 【事実】【推測】【未確認】 becomes a label that
 * keeps its own text. The words are never changed or shortened.
 */
/**
 * The text less the places on the writers' own machines (the shared folder of the project, a Mac's temporary folder, a home
 * folder): they mean nothing on another machine, so the screen leaves them out, with the brackets they leave empty. The memo's
 * name and date stay.
 */
export function withoutLocalPaths(text: string): string {
  return text
    .replace(/[、,]?\s*(?:手順\s*)?(?:project files の\s*`[^`]*`|`?(?:Macの\s*)?(?:\/mnt\/project-files|\/private\/tmp|~\/)[^\s)）、。`]*`?)/g, "")
    .replace(/\(\s*\)|（\s*）/g, "")
    .replace(/([(（])\s*[、,]\s*/g, "$1")
    .replace(/\s+([)）、。])/g, "$1")
    .replace(/ {2,}/g, " ");
}

/** A design document's name with what it points at in it: `quantity-engine.md 4.2a`, `qql.md 2.9b・2.9e`, `dsl.md「指数」`, `dsl.md の \`fx_bar\``. */
const DOC = String.raw`[A-Za-z][\w-]*\.md(?:\s*§?\s*\d+(?:\.\d+)*[a-z]?(?:[・、]\d+(?:\.\d+)*[a-z]?)*(?:章|節)?)?(?:\s*(?:の\s*\`[^\`]*\`(?:\s*の\s*field)?|「[^」]*」|の例は\d+|の注|規則\d+))?`;

/**
 * The text as the screen says it to someone who has only the app: the design documents are not in
 * what is handed out, so their names in the running text are left out (the row's 出典 keeps them, folded, for whoever has the
 * repository), with the brackets and separators they leave empty; the parts' own names are said in plain words (Service → アプリ,
 * Data Plane → 保存したデータ). The ledger itself (known-limits.md) keeps them.
 */
export function forScreen(text: string): string {
  return withoutLocalPaths(text)
    .replace(new RegExp(String.raw`比べ方は\s*` + DOC, "g"), "")
    .replace(new RegExp(String.raw`(?:[、,]\s*)?` + DOC, "g"), "")
    .replace(/Data Plane/g, "保存したデータ")
    .replace(/ ?Service ?(?=[がはのにをからへ])/g, "アプリ")
    .replace(/([(（〔])\s*[、,。]\s*/g, "$1")
    .replace(/\s*[、,。]\s*([)）〕])/g, "$1")
    .replace(/\(\s*\)|（\s*）|〔\s*〕/g, "")
    .replace(/。。/g, "。").replace(/、、/g, "、")
    .replace(/\s+([)）、。〕])/g, "$1");
}

/** A sentence of the ledger for the running text of the screen (forScreen); `docs` keeps the documents' names (the 出典). */
export function Sentence({ text: raw, docs = false }: { text: string; docs?: boolean }) {
  const text = docs ? withoutLocalPaths(raw) : forScreen(raw);
  const out: ReactNode[] = [];
  const pattern = /\*\*([^*]+)\*\*|``\s*(.+?)\s*``|`([^`]+)`|\[([^\]]+)\]\([^)]*\)|(【(?:事実|推測|未確認)】)/g;
  let from = 0;
  let key = 0;
  for (const m of text.matchAll(pattern)) {
    if (m.index > from) out.push(text.slice(from, m.index));
    if (m[1] !== undefined) out.push(<strong key={key++}>{m[1]}</strong>);
    else if (m[2] !== undefined) out.push(<code key={key++}>{m[2]}</code>);
    else if (m[3] !== undefined) out.push(<code key={key++}>{m[3]}</code>);
    else if (m[4] !== undefined) out.push(m[4]);
    else out.push(<span key={key++} className={`rules-label rules-label-${LABELS[m[5]]}`}>{m[5]}</span>);
    from = m.index + m[0].length;
  }
  if (from < text.length) out.push(text.slice(from));
  return <>{out}</>;
}

/** The introduction: paragraphs and `- ` lists, as in the document. */
export function Intro({ text: raw }: { text: string }) {
  const text = forScreen(raw);
  const blocks: { list: boolean; lines: string[] }[] = [];
  for (const line of text.split("\n")) {
    if (line.trim() === "") { blocks.push({ list: false, lines: [] }); continue; }
    const item = line.startsWith("- ");
    const last = blocks[blocks.length - 1];
    if (last && last.lines.length > 0 && last.list === item) last.lines.push(item ? line.slice(2) : line);
    else blocks.push({ list: item, lines: [item ? line.slice(2) : line] });
  }
  return <>{blocks.filter(b => b.lines.length > 0).map((b, i) => b.list
    ? <ul key={i}>{b.lines.map((l, j) => <li key={j}><Sentence text={l} /></li>)}</ul>
    : <p key={i}><Sentence text={b.lines.join(" ")} /></p>)}</>;
}
