import type { JpScriptVariable, Parameter, ScriptArgument } from "./api";
import { ParameterName } from "./ParameterName";
import { keyOf, t, useLang, type MessageKey } from "./i18n";
import { tn } from "./i18n/nodes";

/** An expression for a list: cut when it is long (the whole text is its tooltip). */
const shortened = (text: string, max = 48) => {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
};

const CALLS: { call: ScriptArgument["call"]; title: MessageKey; rule: MessageKey }[] = [
  { call: "entry", title: keyOf("ss.call.entry"), rule: keyOf("ss.rule.all") },
  { call: "exit", title: keyOf("ss.call.exit"), rule: keyOf("ss.rule.any") },
  { call: "exit_held", title: keyOf("ss.call.exitHeld"), rule: keyOf("ss.rule.any") },
  { call: "exit1", title: keyOf("ss.call.exit1"), rule: keyOf("ss.rule.any") },
  { call: "exit2", title: keyOf("ss.call.exit2"), rule: keyOf("ss.rule.any") },
  { call: "exit3", title: keyOf("ss.call.exit3"), rule: keyOf("ss.rule.any") },
  { call: "exit4", title: keyOf("ss.call.exit4"), rule: keyOf("ss.rule.any") },
  { call: "select", title: keyOf("ss.call.select"), rule: keyOf("ss.rule.all") },
];

/**
 * What the script is made of, read from its analysis (the backend's lowering, not the text here): the variables by what
 * they read, and the conditions each statement is made of, by the variable's name when a condition is just one. Each name
 * moves the editor to its place in the script. It shows the structure only; it never decides anything.
 * Without `onJump` it is a page to read: the names are plain text and there is no editor to move (ユーザー要望 2026-11-21
 * 「変数名、コメントも編集画面にしかないので、見たいだけでも誤編集リスクがある」).
 */
export function ScriptStructure({ variables, args, parameters, onJump, title = t("ss.title") }: {
  variables: JpScriptVariable[];
  args: ScriptArgument[];
  /** The script's parameters, each with its comment (listed above the conditions when given). */
  parameters?: Parameter[];
  /** Move the script editor to the character offset (a Unicode scalar offset from the script's start) and select `end`. */
  onJump?: (span: { start: number; end: number }) => void;
  /** The heading, which also names the region (two of them can be on one page). */
  title?: string;
}) {
  useLang();
  const name = (text: string, span: { start: number; end: number }, tip?: string) => onJump
    ? <button type="button" className="link" title={tip} onClick={() => onJump(span)}>{text}</button>
    : <span title={tip}>{text}</span>;
  const market = variables.filter(v => v.kind === "market").length;
  const holding = variables.length - market;
  const unused = variables.filter(v => !v.used);
  return <aside className="strategy-structure" aria-label={title}>
    <h3>{title}</h3>
    <p className="muted">
      {t("ss.vars", { n: variables.length, market, holding })}
      {unused.length > 0 && <>{tn(keyOf("ss.unused"), { list: unused.map((v, i) => <span key={v.name}>{i > 0 && t("ss.listSep")}{name(v.comment ?? v.name, v.span, v.comment ? v.name : undefined)}</span>) })}</>}
    </p>
    {parameters && parameters.length > 0 && <section className="strategy-structure-call" aria-label="parameter">
      <h4>parameter <small className="muted">{t("ss.paramCount", { n: parameters.length })}</small></h4>
      <ul>{parameters.map(p => <li key={p.name}><ParameterName p={p} /><small className="muted">{t("ss.default", { value: String(p.default) })}</small></li>)}</ul>
    </section>}
    {CALLS.map(({ call, title, rule }) => {
      const conditions = args.filter(a => a.call === call).sort((a, b) => a.index - b.index);
      if (!conditions.length) return null;
      return <section key={call} className="strategy-structure-call" aria-label={t(title)}>
        <h4>{t(title)} <small className="muted">{t("ss.conditions", { n: conditions.length, rule: t(rule) })}</small></h4>
        <ol>
          {conditions.map(a => {
            const variable = a.name ? variables.find(v => v.name === a.name) : undefined;
            // One line: the variable's comment first when it has one (its name small beside it), else the name, else the expression cut.
            const label = variable?.comment ?? a.name ?? shortened(a.expanded);
            // The whole expression opens in place: a title shows nothing on a phone, and a long one is cut in the list.
            const whole = a.expanded.replace(/\s+/g, " ").trim();
            return <li key={`${call}${a.index}`}>
            {name(label, a.span, a.expanded)}
            {variable?.comment && <small className="muted strategy-structure-name"> {a.name}</small>}
            {variable?.kind === "position" && <small className="muted">{t("ss.readsHolding")}</small>}
            {whole !== label && <details className="strategy-structure-whole"><summary>{t("ss.showWhole")}</summary><code>{whole}</code></details>}
          </li>;
          })}
        </ol>
      </section>;
    })}
  </aside>;
}

/** The stop moved while held and the levels by the close (stop_trail…take_profit_close, strategy.md 2.2a, 旧番号 1503) come only when written. */
type Level = number | string | null;
type FxSideRules = { entry?: string | null; exit?: string | null; stop_loss?: Level; take_profit?: Level; max_bars?: number | string | null;
  stop_trail?: Level; stop_breakeven?: Level; stop_step?: number | null; stop_loss_close?: Level; take_profit_close?: Level };
/** A stop or a take written as a ratio of the entry price (0.002) in percent, or the expression as written. */
const level = (v: number | string, of: "entry" | "close" = "entry") => typeof v === "number" ? t("ss.level", { of: of === "close" ? t("ss.price.close") : t("ss.price.entry"), pct: +(v * 100).toPrecision(6) }) : v;
/** The statements a trial follows but a binding does not take yet (400 STRATEGY_TRIAL_ONLY, strategy.md 2.2a). */
const TRIAL_ONLY = ["stop_trail", "stop_breakeven", "stop_step", "stop_loss_close", "take_profit_close"] as const;
const word = (name: string) => new RegExp(`(^|[^A-Za-z0-9_$.])${name.replace(/[^A-Za-z0-9_]/g, "")}(?![A-Za-z0-9_])`);

/**
 * 構成 of a script of the FX market (strategy.md 2.2a): its `name = …` lines and each side's rules, read from the trial's keys
 * the analysis gives (`fx`), which carry no places in the script; a name moves the editor to its first line when there is one.
 * A variable is used when a rule or another variable reads it.
 */
export function FxScriptStructure({ fx, variables, script, onJump, title = t("ss.title") }: {
  fx: { let: Record<string, string>; long: unknown; short: unknown };
  variables: { name: string; comment: string | null }[];
  /** The script, to find a name's line (without it, or `onJump`, the names are plain text). */
  script?: string;
  onJump?: (span: { start: number; end: number }) => void;
  title?: string;
}) {
  useLang();
  const sides = ([["long", keyOf("ss.long")], ["short", keyOf("ss.short")]] as const)
    .map(([key, heading]) => ({ key, heading, rules: (fx[key] ?? null) as FxSideRules | null }))
    .filter(s => s.rules);
  const read = [...sides.flatMap(s => [s.rules!.entry, s.rules!.exit, s.rules!.stop_loss, s.rules!.take_profit, s.rules!.max_bars,
    s.rules!.stop_trail, s.rules!.stop_breakeven, s.rules!.stop_loss_close, s.rules!.take_profit_close])
    .filter((x): x is string => typeof x === "string")];
  const names = variables.map(v => v.name);
  const used = (name: string) => read.some(t => word(name).test(t)) || names.some(o => o !== name && word(name).test(fx.let[o] ?? ""));
  const unused = variables.filter(v => !used(v.name));
  const place = (name: string) => {
    // A variable (`name = …`) or a `carry name = … from …` row (dsl.md 3章, 旧番号 1524).
    const at = script ? new RegExp(`(^|\\n)\\s*(?:carry\\s+)?(${name.replace(/[^A-Za-z0-9_]/g, "")})\\s*=`).exec(script) : null;
    if (!at) return undefined;
    // The last match of the name: `carry a =` holds an "a" in its word carry too.
    const start = Array.from(script!.slice(0, at.index + at[0].lastIndexOf(at[2]))).length;
    return { start, end: start + Array.from(name).length };
  };
  const label = (v: { name: string; comment: string | null }) => {
    const span = onJump ? place(v.name) : undefined;
    const text = v.comment ?? v.name;
    return span ? <button type="button" className="link" title={v.comment ? v.name : undefined} onClick={() => onJump!(span)}>{text}</button>
      : <span title={v.comment ? v.name : undefined}>{text}</span>;
  };
  // [what, text, whether the text is an expression as written]
  const rows = (r: FxSideRules) => ([
    [t("ss.row.entry"), r.entry ?? null, true],
    [t("ss.row.exit"), r.exit ?? null, true],
    [t("ss.row.stopLoss"), r.stop_loss == null ? null : level(r.stop_loss), typeof r.stop_loss === "string"],
    [t("ss.row.takeProfit"), r.take_profit == null ? null : level(r.take_profit), typeof r.take_profit === "string"],
    [t("ss.row.maxBars"), r.max_bars == null ? null : t("ss.bars", { n: r.max_bars }), false],
    // The width of stop_trail is of each bar's close (qql.md 2.11 規則4a); the others are of the entry price.
    [t("ss.row.stopTrail"), r.stop_trail == null ? null : level(r.stop_trail, "close"), typeof r.stop_trail === "string"],
    [t("ss.row.stopBreakeven"), r.stop_breakeven == null ? null : typeof r.stop_breakeven === "number" ? t("ss.breakevenWhen", { level: level(r.stop_breakeven) }) : r.stop_breakeven, typeof r.stop_breakeven === "string"],
    [t("ss.row.stopStep"), r.stop_step == null ? null : level(r.stop_step), false],
    [t("ss.row.stopLossClose"), r.stop_loss_close == null ? null : level(r.stop_loss_close), typeof r.stop_loss_close === "string"],
    [t("ss.row.takeProfitClose"), r.take_profit_close == null ? null : level(r.take_profit_close), typeof r.take_profit_close === "string"],
  ] as const).filter(([, v]) => v !== null) as [string, string, boolean][];
  // A `carry` row comes as a let that says so (`carry 式 from 初めの式`, qql.md 2.11).
  const trialOnly = sides.some(s => TRIAL_ONLY.some(k => s.rules![k] != null)) || Object.values(fx.let ?? {}).some(t => /^\s*carry\s[\s\S]*\sfrom\s/.test(t));
  return <aside className="strategy-structure" aria-label={title}>
    <h3>{title}</h3>
    {trialOnly && <p className="muted" role="note">{t("ss.trialOnly")}</p>}
    <p className="muted">
      {t("ss.varsFx", { n: variables.length })}
      {unused.length > 0 && <>{tn(keyOf("ss.unused"), { list: unused.map((v, i) => <span key={v.name}>{i > 0 && t("ss.listSep")}{label(v)}</span>) })}</>}
    </p>
    {variables.length > 0 && <section className="strategy-structure-call" aria-label={t("ss.variables")}>
      <h4>{t("ss.variables")}</h4>
      <ul>{variables.map(v => <li key={v.name}>{label(v)}{v.comment && <small className="muted strategy-structure-name"> {v.name}</small>}
        {fx.let[v.name] && <details className="strategy-structure-whole"><summary>{t("ss.showExpr")}</summary><code>{fx.let[v.name]}</code></details>}</li>)}</ul>
    </section>}
    {sides.map(s => <section key={s.key} className="strategy-structure-call" aria-label={t(s.heading)}>
      <h4>{t(s.heading)}</h4>
      <ul>{rows(s.rules!).map(([k, v, expression]) => <li key={k}>{k}: {expression ? <code>{shortened(v, 64)}</code> : v}
        {v.replace(/\s+/g, " ").trim().length > 64 && <details className="strategy-structure-whole"><summary>{t("ss.showWhole")}</summary><code>{v}</code></details>}</li>)}</ul>
    </section>)}
  </aside>;
}
