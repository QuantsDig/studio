import { useT } from "./i18n";

/**
 * データ設定「リアルタイムの足」(the user, 2026-12-06 13:25; 12-06): apart from the pairs chosen
 * (為替の対象ペア), the bars made from the live rates of every pair, with nothing to set. Only says what they are for.
 */
export default function FxKeepOverview() {
  const t = useT();
  return <section className="setup-basics fx-keep" id="setup-fx-live" aria-label={t("fol.keep.label")}>
    <div>
      <span>{t("fol.keep.title")} <strong>{t("fol.keep.strong")}</strong></span>
      <small>{t("fol.keep.body")}</small>
      <small className="muted">{t("fol.keep.note", { title: t("fol.fx.title") })}</small>
    </div>
  </section>;
}
