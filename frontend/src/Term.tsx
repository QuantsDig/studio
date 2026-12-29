/**
 * A small 「?」 next to a word of the screen. A press shows the word's entry of the handbook's glossary (docs/handbook/12-glossary.md)
 * in place, beside the word, with a link to the whole glossary (another tab took the reader away from the
 * screen). Each name is a `### ` heading of the glossary (Term.test.tsx checks it), so a renamed heading fails a test. The text is read
 * from the glossary page itself, so the screen and the handbook never say two things.
 */
import { useEffect, useRef, useState, type MouseEvent } from "react";
import { docsHref, docsTitle } from "./handbookWeb";

export const TERMS = [
  "スリッページ", "手数料", "bps", "税", "約定", "寄付き", "成行・指値", "単元", "保有上限", "母集団", "試算", "損切り・利確",
  "勝率", "損益比", "利益÷損失", "最大下落", "期待値", "分布", "過学習",
  "銘柄別の評価", "勝ち側・負け側", "中央値", "期待値との差", "良い所", "探す期間・確かめる期間", "順位の相関",
  "pips", "BID・ASK", "スプレッド", "中値", "スワップ", "証拠金", "レバレッジ", "ロスカット", "建玉",
  "ペーパー口座", "実口座", "発注の段階",
] as const;
export type TermName = typeof TERMS[number];
/** The names the moved screens (with no Japanese in their code, i18n.test.ts) ask the glossary for. The glossary itself is the handbook's, in Japanese. */
export const TERM = {
  slippage: "スリッページ", fee: "手数料", bps: "bps", lot: "単元", maxPositions: "保有上限", maxDrawdown: "最大下落", sides: "勝ち側・負け側", population: "母集団",
  pips: "pips", profitFactor: "利益÷損失", margin: "証拠金", swap: "スワップ", lossCut: "ロスカット", bidAsk: "BID・ASK",
  perInstrument: "銘柄別の評価", difference: "期待値との差", holdPeriod: "探す期間・確かめる期間", overfit: "過学習", rankCorr: "順位の相関",
  median: "中央値", goodPlace: "良い所",
  spread: "スプレッド",
} as const satisfies Record<string, TermName>;

/** The app's own copy of the glossary, which the 「?」 reads in place; the links open the site's (handbookWeb.ts). */
export const GLOSSARY = "/handbook/12-glossary.html";
export const termHref = (name: TermName) => docsHref("12-glossary", name);

/** The glossary page, read once per screen (read again after a failure). */
let glossary: Promise<Document> | undefined;
export function readGlossary(): Promise<Document> {
  glossary ??= fetch(GLOSSARY).then(r => r.ok ? r.text() : Promise.reject(new Error(`HTTP ${r.status}`)))
    .then(t => new DOMParser().parseFromString(t, "text/html"))
    .catch(e => { glossary = undefined; throw e; });
  return glossary;
}

/** The paragraphs of a word's entry: the text after its heading, up to the next heading. Text only (no markup is carried over). */
export function definitionOf(doc: Document, name: string): string[] {
  const out: string[] = [];
  for (let n = doc.getElementById(name)?.nextElementSibling; n && !/^H[1-6]$/.test(n.tagName); n = n.nextElementSibling) {
    const t = n.textContent?.replace(/\s+/g, " ").trim();
    if (t) out.push(t);
  }
  return out;
}

export function Term({ name }: { name: TermName }) {
  const [open, setOpen] = useState(false);
  // undefined while reading, null when the glossary could not be read.
  const [text, setText] = useState<string[] | null>();
  const box = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!open) return;
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") setOpen(false); };
    const away = (e: PointerEvent) => { if (box.current && !box.current.contains(e.target as Node)) setOpen(false); };
    window.addEventListener("keydown", key);
    window.addEventListener("pointerdown", away);
    return () => { window.removeEventListener("keydown", key); window.removeEventListener("pointerdown", away); };
  }, [open]);
  const press = (e: MouseEvent) => {
    // A press with a key held (a new tab, a new window) keeps the link's own way.
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    e.stopPropagation();
    setOpen(o => !o);
    if (text === undefined) readGlossary().then(d => setText(definitionOf(d, name))).catch(() => setText(null));
  };
  // A press inside the box does not open or close a fold it sits in (a 「?」 in a <summary>).
  const inside = (e: MouseEvent) => { e.stopPropagation(); if (!(e.target as Element).closest("a, button")) e.preventDefault(); };
  return <span className="term" ref={box}>
    <a className="term-link" href={termHref(name)} target="_blank" rel="noopener" title={`${name}とは（用語集）`} aria-label={`${name}とは（用語集）`}
      aria-expanded={open} onClick={press}>?</a>
    {open && <span className="term-pop" role="note" aria-label={`${name}とは`} onClick={inside}>
      <strong className="term-pop-name">{name}</strong>
      {text === undefined ? <span className="term-pop-p muted">読んでいます…</span>
        : text === null || text.length === 0 ? <span className="term-pop-p muted">説明を読めませんでした。用語集で開いてください。</span>
        : text.map((p, i) => <span key={i} className="term-pop-p">{p}</span>)}
      <span className="term-pop-actions">
        <a href={termHref(name)} target="_blank" rel="noopener" title={docsTitle()}>用語集で開く</a>
        <button type="button" className="link" onClick={() => setOpen(false)}>閉じる</button>
      </span>
    </span>}
  </span>;
}
