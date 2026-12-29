import { NOT_ADVICE } from "./brand";
import { t, useLang } from "./i18n";

/**
 * What the numbers on the screen are and are not (brand.ts NOT_ADVICE). The Japanese sentence is the authoritative one and is shown as it is;
 * in English the translation is shown with a note that it is a translation, and the Japanese original beside it.
 */
export function NotAdvice({ className }: { className: string }) {
  const lang = useLang();
  if (lang !== "en") return <p className={className}>{NOT_ADVICE}</p>;
  return <>
    <p className={className}>{t("brand.notAdvice")} <small className="not-advice-translation">{t("brand.notAdviceTranslation")}</small></p>
    <details className="not-advice-original"><summary>{t("brand.notAdviceOriginal")}</summary><p lang="ja" className="muted">{NOT_ADVICE}</p></details>
  </>;
}
