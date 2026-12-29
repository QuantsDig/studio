import type { StrategyAnalysis } from "./api";
import { ExpandedCalls } from "./DslEditor";
import { PartUses } from "./PartUses";
import { t, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { MARKETS, readMarkets, readPriceBand } from "./ScriptMarkets";

const yen = (text: string) => num(Number(text));

/** The price band as a person reads it (`500..5000` → 500〜5,000円; one end alone says which). */
export function bandText(band: string | null): string {
  if (band === null) return t("sf.noLimit");
  const [lo, hi] = band.split("..");
  if (lo && hi) return t("sf.bandRange", { lo: yen(lo), hi: yen(hi) });
  return lo ? t("sf.bandFrom", { lo: yen(lo) }) : t("sf.bandTo", { hi: yen(hi) });
}

/** The markets the universe is restricted to, in words. */
export function marketsText(script: string): string {
  const chosen = readMarkets(script);
  if (chosen === null) return t("sf.marketUnreadable");
  if (chosen.length === MARKETS.length) return t("sf.marketAll");
  return MARKETS.filter(m => chosen.includes(m.code)).map(m => t("smk.label", { name: m.label, code: m.code })).join(t("sf.dotSep"));
}

/**
 * What the edit screen shows about a saved script beyond its text, read only: the market and price band of the universe, the data it
 * imports, the parts it uses, the saved Features it calls (and what they expand to), and a selection when it has one. Nothing here can be
 * typed into, so looking never risks an edit.
 */
export default function StrategyFacts({ script, analysis }: { script: string; analysis: StrategyAnalysis }) {
  useLang();
  const selection = Boolean(analysis.outlines?.selection);
  return <section className="strategy-facts" aria-label={t("sf.title")}>
    <h3>{t("sf.title")}</h3>
    <dl className="feature-definition">
      <dt>{t("sf.market")}</dt><dd>{marketsText(script)}</dd>
      <dt>{t("sf.band")}</dt><dd>{bandText(readPriceBand(script))}{readPriceBand(script) !== null && <small className="muted">{t("sf.bandBasis")}</small>}</dd>
      <dt>{t("sf.data")}</dt><dd>{analysis.imports.length ? analysis.imports.map(i => `${i.alias} = ${i.asset_id}${i.primary ? t("sf.primary") : ""}`).join(t("sf.commaSep")) : t("sf.none")}</dd>
      {selection && <><dt>{t("sf.selection")}</dt><dd>{t("sf.selectionYes")}<small className="muted">{t("sf.selectionNote")}</small></dd></>}
    </dl>
    <PartUses uses={analysis.parts ?? []} />
    <ExpandedCalls calls={analysis.calls ?? []} />
  </section>;
}
