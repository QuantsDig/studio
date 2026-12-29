import { RULE_TYPES, type RuleType } from "./ruleTypes";
import { keyOf, t, useLang } from "./i18n";
import { tn } from "./i18n/nodes";

/** "型から始める": shown on the empty Strategy screen. Choosing one writes its script and name; nothing is saved. */
export function RuleTypePicker({ onPick }: { onPick: (type: RuleType) => void }) {
  useLang();
  return <section className="rule-types" aria-label={t("rule.picker.aria")}>
    <h3>{t("rule.picker.title")}</h3>
    <p className="muted">{t("rule.picker.note")}</p>
    <ul>{RULE_TYPES.map(type => <li key={type.id}>
      <button type="button" className="secondary" onClick={() => onPick(type)}>{type.title}</button>
      <span className="muted">{tn(keyOf("rule.picker.line"), { purpose: <em>{type.purpose}</em>, buyLabel: <strong>{t("rule.picker.buy")}</strong>, sellLabel: <strong>{t("rule.picker.sell")}</strong>, buy: type.buy, sell: type.sell })}</span>
    </li>)}</ul>
  </section>;
}
