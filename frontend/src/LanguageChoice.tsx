import { LANGS, keyOf, setLang, useLang, useT, type Lang, type MessageKey } from "./i18n";

/** Each language is named in its own words, so it can be found from the other language's screen too. */
const NAME: Record<Lang, MessageKey> = { ja: keyOf("lang.ja"), en: keyOf("lang.en") };

/** The language of the screen (旧番号 1449): kept on this device (`qrp.lang`) and applied at once. */
export default function LanguageChoice() {
  const t = useT();
  const lang = useLang();
  return (
    <section className="setup-basics" id="setup-language" aria-label={t("lang.label")}>
      <div>
        <fieldset className="language-choice">
          <legend>{t("lang.label")}</legend>
          {LANGS.map(l => (
            <label key={l}>
              <input type="radio" name="language" value={l} checked={lang === l} onChange={() => setLang(l)} /> {t(NAME[l])}
            </label>
          ))}
        </fieldset>
        <small className="muted">{t("lang.note")}</small>
      </div>
    </section>
  );
}
