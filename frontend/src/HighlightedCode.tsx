import type { ReactNode } from "react";
import { FALLBACK_KEYWORDS, highlightJsonLine, highlightLine, type Token } from "./dslHighlight";

const FALLBACK = new Set([...FALLBACK_KEYWORDS, "market", "let", "long", "short"]);

/** Which colouring a text takes: a script, JSON, or JSON when it starts like JSON and a script otherwise. */
export type CodeLanguage = "dsl" | "json" | "auto";

function languageOf(text: string, language: CodeLanguage): "dsl" | "json" {
  if (language !== "auto") return language;
  return /^\s*[[{]/.test(text) ? "json" : "dsl";
}

/** One line in coloured spans (the tokens do not overlap and are in order). */
function line(text: string, tokens: Token[], key: number, last: boolean): ReactNode {
  const out: ReactNode[] = [];
  let at = 0;
  for (const t of [...tokens].sort((a, b) => a.from - b.from)) {
    if (t.from < at) continue;
    if (t.from > at) out.push(text.slice(at, t.from));
    out.push(<span key={t.from} className={t.cls}>{text.slice(t.from, t.to)}</span>);
    at = t.to;
  }
  if (at < text.length) out.push(text.slice(at));
  return <span key={key}>{out}{last ? "" : "\n"}</span>;
}

/**
 * A script or a JSON text shown to read, in the colours of the script box (`dslHighlight`). The text is the same text, only coloured:
 * copying it gives the text back. `keywords`: the words coloured as keywords (the backend's list when the caller has it).
 */
export function HighlightedCode({ text, language = "dsl", className, keywords }: {
  text: string; language?: CodeLanguage; className?: string; keywords?: ReadonlySet<string>;
}) {
  const lang = languageOf(text, language);
  const words = keywords ?? FALLBACK;
  const lines = text.split("\n");
  return <pre className={className} data-language={lang}>{lines.map((l, i) =>
    line(l, lang === "json" ? highlightJsonLine(l) : highlightLine(l, words), i, i === lines.length - 1))}</pre>;
}
