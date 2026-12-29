import { useEffect, useState, type ReactNode } from "react";
import { ApiError, consentApi, type Consent, type LegalDocument } from "./api";
import { PRODUCT_NAME } from "./brand";
import { Link } from "./nav";
import { useT } from "./i18n";

/**
 * The terms and the data handling (docs/spec/runtime.md 1.10): read before the first use (ConsentScreen), and at any time
 * afterwards at /legal (from the data settings and the handbook). The text is the Service's own copy of docs/legal/*.md.
 */

const jst = (at: string) => new Date(at).toLocaleString("ja-JP", { timeZone: "Asia/Tokyo", year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" });

/** The little Markdown the documents are written in: headings, lists, tables, paragraphs; **bold**, `code` and links. A leading block of
 *  `version:` lines (or `---` front matter) is the version, shown apart. */
export function LegalText({ text, title }: { text: string; title?: string }) {
  // The document's own first heading is left out where the screen already heads it with the same title.
  const stripped = text.replace(/^---\n[\s\S]*?\n---\n/, "").replace(/^(?:version:.*\n)+/, "");
  const body = title ? stripped.replace(new RegExp(`^\\s*#\\s+${title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*\n`), "") : stripped;
  const blocks: ReactNode[] = [];
  const lines = body.split("\n");
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) { i += 1; continue; }
    const heading = /^(#{1,4})\s+(.*)$/.exec(line);
    if (heading) {
      const level = Math.min(heading[1].length + 1, 5);
      const Tag = `h${level}` as "h2";
      blocks.push(<Tag key={i}>{inline(heading[2])}</Tag>);
      i += 1; continue;
    }
    if (/^\s*\|/.test(line)) {
      const rows: string[][] = [];
      while (i < lines.length && /^\s*\|/.test(lines[i])) {
        const cells = lines[i].trim().replace(/^\||\|$/g, "").split("|").map(c => c.trim());
        if (!cells.every(c => /^:?-{2,}:?$/.test(c))) rows.push(cells);
        i += 1;
      }
      const [head, ...rest] = rows;
      blocks.push(<div key={i} className="legal-table" role="region" aria-label="表" tabIndex={0}><table>
        <thead><tr>{head.map((c, j) => <th key={j} scope="col">{inline(c)}</th>)}</tr></thead>
        <tbody>{rest.map((r, k) => <tr key={k}>{r.map((c, j) => <td key={j}>{inline(c)}</td>)}</tr>)}</tbody>
      </table></div>);
      continue;
    }
    const item = /^\s*(?:[-*]|(\d+)\.)\s+(.*)$/;
    if (item.test(line)) {
      const first = item.exec(line)![1];
      const ordered = first !== undefined;
      const items: string[] = [];
      while (i < lines.length && item.test(lines[i])) {
        let t = item.exec(lines[i])![2];
        i += 1;
        // A line indented under an item continues it.
        while (i < lines.length && /^\s{2,}\S/.test(lines[i]) && !item.test(lines[i])) { t += ` ${lines[i].trim()}`; i += 1; }
        items.push(t);
        // Numbered items set apart by blank lines (docs/legal/terms.md) stay one list: 1 to 12, not twelve lists of 1.
        if (ordered) {
          let j = i;
          while (j < lines.length && !lines[j].trim()) j += 1;
          if (j > i && j < lines.length && item.exec(lines[j])?.[1] !== undefined) i = j;
        }
      }
      blocks.push(ordered
        ? <ol key={i} start={Number(first)}>{items.map((t, k) => <li key={k}>{inline(t)}</li>)}</ol>
        : <ul key={i}>{items.map((t, k) => <li key={k}>{inline(t)}</li>)}</ul>);
      continue;
    }
    const para: string[] = [];
    while (i < lines.length && lines[i].trim() && !/^(#{1,4}\s|\s*\||\s*(?:[-*]|\d+\.)\s)/.test(lines[i])) { para.push(lines[i].trim()); i += 1; }
    blocks.push(<p key={i}>{inline(para.join(""))}</p>);
  }
  return <div className="legal-text">{blocks}</div>;
}

function inline(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  const pattern = /\[([^\]]+)\]\(([^)\s]+)\)|`([^`]+)`|\*\*([^*]+)\*\*/g;
  let last = 0;
  for (const match of text.matchAll(pattern)) {
    const at = match.index ?? 0;
    if (at > last) out.push(text.slice(last, at));
    const [, label, href, code, bold] = match;
    if (label !== undefined) out.push(/^https:\/\//.test(href) ? <a key={at} href={href} target="_blank" rel="noopener noreferrer">{label}</a> : /^\/(?![/\\])/.test(href) ? <Link key={at} href={href}>{label}</Link> : label);
    else if (code !== undefined) out.push(<code key={at}>{code}</code>);
    else out.push(<strong key={at}>{bold}</strong>);
    last = at + match[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/** What this machine agreed to, in one line. */
function agreedLine(d: LegalDocument): string {
  if (!d.agreed) return "まだ同意していません。";
  const at = jst(d.agreed.at);
  return d.agreed.version === d.version ? `この版に同意済み（${at}）。` : `前の版 ${d.agreed.version} に同意済み（${at}）。この版にはまだ同意していません。`;
}

/** Shown only when a Service says `needed` (it does not now: the Windows installer takes the consent, and the Service stops nothing
 *  for it; runtime.md 1.10). An AI does not agree: there is no MCP tool that records it. */
export function ConsentScreen({ consent, agreed }: { consent: Consent; agreed: (c: Consent) => void }) {
  const [documents, setDocuments] = useState(consent.documents);
  const [checked, setChecked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const changed = documents.some(d => d.agreed !== null);
  const agree = async () => {
    setBusy(true); setError("");
    try {
      const after = await consentApi.agree(documents);
      if (after.needed) { setDocuments(after.documents); setChecked(false); setError("同意を記録できませんでした。もう一度読んで押してください。"); }
      else agreed(after);
    } catch (e) {
      if (e instanceof ApiError && e.code === "CONSENT_VERSION") {
        // The documents changed while the screen was open: the new ones are read again, and agreed to again.
        const now = await consentApi.get().catch(() => undefined);
        if (now) setDocuments(now.documents);
        setChecked(false);
        setError("読んでいる間に文書の版が変わりました。新しい版を読んでから、もう一度押してください。");
      } else if (e instanceof ApiError && e.code === "LAN_LOCAL_ONLY") {
        setError("同意は、自宅LANの端末からはできません（この機械の画面か、Tailscale 経由で開いた画面からできます）。");
      } else setError(e instanceof Error ? e.message : String(e));
    }
    setBusy(false);
  };
  return <div className="consent-screen">
    <h1>{changed ? "利用条件とデータの取り扱いが変わりました" : `${PRODUCT_NAME} を使う前に`}</h1>
    <p>{changed ? "前に同意した版から変わりました。読んで同意すると、そのまま続きから使えます。" : "利用条件と、データの取り扱いを読んでください。同意すると使い始められます。"}
      同意の記録はこの機械の中にだけ残り、どこにも送りません。</p>
    {documents.map(d => <section key={d.id} className="consent-document" aria-labelledby={`consent-${d.id}`}>
      <h2 id={`consent-${d.id}`}>{d.title}<small className="muted">版 {d.version}</small></h2>
      {d.agreed && <p className="muted">{agreedLine(d)}</p>}
      <div className="consent-scroll" role="region" aria-label={`${d.title}の本文`} tabIndex={0}><LegalText text={d.text} title={d.title} /></div>
    </section>)}
    <div className="consent-actions">
      <label><input type="checkbox" checked={checked} onChange={e => setChecked(e.target.checked)} /> {documents.map(d => `「${d.title}」`).join("と")}を読み、同意します</label>
      <button type="button" onClick={() => void agree()} disabled={!checked || busy}>{busy ? "記録しています…" : "同意して始める"}</button>
      {error && <p role="alert">{error}</p>}
    </div>
  </div>;
}

/** /legal: the documents and what this machine agreed to, at any time. */
export function LegalPage() {
  const [consent, setConsent] = useState<Consent | null>();
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    consentApi.get().then(c => { if (live) { if (Array.isArray(c?.documents)) setConsent(c); else { setConsent(null); setError("この版の Service は、利用条件とデータの取り扱いを持っていません。"); } } }, e => { if (live) { setConsent(null); setError(e instanceof ApiError && e.status === 404 ? "この版の Service は、利用条件とデータの取り扱いを持っていません。" : e instanceof Error ? e.message : String(e)); } });
    return () => { live = false; };
  }, []);
  // `/legal#privacy` opens at that document once it is drawn.
  useEffect(() => { if (consent && location.hash) document.getElementById(location.hash.slice(1))?.scrollIntoView(); }, [consent]);
  return <div className="legal-page">
    <h1>利用条件とデータの取り扱い</h1>
    {consent === undefined ? <p role="status">読んでいます…</p>
      : consent === null ? <p role="alert">読めませんでした: {error}</p>
      : <>
        <nav className="setup-jump" aria-label="文書">{consent.documents.map(d => <a key={d.id} href={`#${d.id}`}>{d.title}</a>)}</nav>
        {consent.documents.map(d => <section key={d.id} id={d.id} className="legal-document" aria-labelledby={`legal-${d.id}`}>
          <h2 id={`legal-${d.id}`}>{d.title}<small className="muted">版 {d.version}</small></h2>
          <p className="muted">{agreedLine(d)}同意の記録はこの機械の中にだけあります。</p>
          <LegalText text={d.text} title={d.title} />
        </section>)}
      </>}
  </div>;
}

/** The data settings' line: what was agreed to, and where to read it. */
export function LegalSection() {
  const t = useT();
  const [consent, setConsent] = useState<Consent | null>();
  useEffect(() => {
    let live = true;
    // A Service before the documents answers something else (or 404): told as not carrying them.
    consentApi.get().then(c => { if (live) setConsent(Array.isArray(c?.documents) ? c : null); }, () => { if (live) setConsent(null); });
    return () => { live = false; };
  }, []);
  return <section id="setup-legal" aria-label={t("lgl.title")}>
    <h2>{t("lgl.title")}</h2>
    <p className="muted">{consent === undefined ? t("lgl.reading")
      : consent === null || consent.documents.length === 0 ? t("lgl.none")
      : consent.documents.map(d => t("lgl.doc", { title: d.title, v: d.version, agreed: d.agreed?.version === d.version ? t("lgl.doc.agreed") : "" })).join(t("lgl.doc.sep"))}</p>
    <p>{t("lgl.note")}{consent && <> <Link href="/legal">{t("lgl.full")}</Link></>}</p>
  </section>;
}
