import type { Parameter } from "./api";
import { keyOf, t, type MessageKey } from "./i18n";

/** The kind of a number in words (Number・Bool・Int stopped a reader). */
const KIND_WORDS: Record<string, MessageKey> = { Int: keyOf("param.kind.int"), Number: keyOf("param.kind.number"), Bool: keyOf("param.kind.bool") };

/** A parameter's label on one line: its `@comment` first, the `$name（kind in words）` small beside it (the bare one when it has no comment). */
export function ParameterName({ p }: { p: Parameter }) {
  const bare = t("param.bare", { name: p.name, kind: KIND_WORDS[p.kind] ? t(KIND_WORDS[p.kind]) : p.kind });
  // The `@range` written for it: where a search varies it (it does not change what the rules mean).
  const range = p.range ? <small className="muted strategy-structure-name"> {t("param.range", { from: p.range.from, to: p.range.to })}</small> : null;
  // Without `@comment` the name alone does not say what the number is (初見の感想 2026-12-10: s1's $Window・$K): say how to give it one.
  // Only `@comment` names a number (strategy.md 2.2); a `#` line is a free note and is not shown in its place.
  if (!p.comment) return <>{bare}<small className="muted strategy-structure-name" title={t("param.noCommentTitle", { name: p.name })}> {t("param.noComment")}</small>{range}</>;
  return <><span title={bare}>{p.comment}</span><small className="muted strategy-structure-name"> {bare}</small>{range}</>;
}

/**
 * Parameter values on one line: each as its `@comment` and the value (the `$name` in the tooltip), the bare `$name=value` when it has
 * no comment or is not among `parameters` (a result of an older script keeps its names).
 */
export function ParameterValues({ values, parameters = [], separator = " " }: { values: Record<string, unknown>; parameters?: Parameter[]; separator?: string }) {
  return <>{Object.entries(values).map(([name, value], i) => {
    const comment = parameters.find(p => p.name === name)?.comment;
    return <span key={name}>{i > 0 && separator}{comment ? <span title={`$${name}`}>{comment}={String(value)}</span> : `$${name}=${String(value)}`}</span>;
  })}</>;
}
