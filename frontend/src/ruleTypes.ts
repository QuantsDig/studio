import { keyOf, t, type MessageKey } from "./i18n";

/**
 * The trading-rule types offered on the "Strategyを追加" screen ("型から始める"): a few common ways of
 * deciding when to buy and when to sell, each as a script that checks. The scripts are the handbook's
 * (docs/handbook/04-dsl.md, "売買ルールの型"), which the handbook test lowers and type-checks;
 * ruleTypes.test.ts fails when the two differ. Nothing here says how a type performed.
 */
type RuleTypeDef = {
  id: string;
  /** What the type is for, in a few words (the grouping the picker shows). */
  purpose: MessageKey;
  /** When it buys, in plain words (the same words as the handbook). */
  buy: MessageKey;
  sell: MessageKey;
  /** The Strategy's name (starts with "[Sample]", "[サンプル]" in Japanese, so the screen asks for a name change before saving). */
  name: MessageKey;
  title: MessageKey;
  script: string;
};

/** A type as the screens read it: the words come in the language of the moment each time they are read. */
export type RuleType = { id: string; script: string; readonly title: string; readonly purpose: string; readonly buy: string; readonly sell: string; readonly name: string };
const typeOf = (def: RuleTypeDef): RuleType => ({
  id: def.id, script: def.script,
  get title() { return t(def.title); }, get purpose() { return t(def.purpose); }, get buy() { return t(def.buy); }, get sell() { return t(def.sell); }, get name() { return t(def.name); },
});

const DEFS: RuleTypeDef[] = [
  {
    id: "ma-cross",
    purpose: keyOf("rule.purpose.trend"),
    title: keyOf("rule.maCross.title"),
    buy: keyOf("rule.maCross.buy"),
    sell: keyOf("rule.sell.belowMa25"),
    name: keyOf("rule.maCross.name"),
    script: "import primary jquants.equity.daily as s\nentry(s.adj_close > rolling_mean(s.adj_close, 25) & lag(s.adj_close, 1) <= lag(rolling_mean(s.adj_close, 25), 1))\nexit(s.adj_close < rolling_mean(s.adj_close, 25))\n",
  },
  {
    id: "trend-up",
    purpose: keyOf("rule.purpose.trend"),
    title: keyOf("rule.trendUp.title"),
    buy: keyOf("rule.trendUp.buy"),
    sell: keyOf("rule.sell.belowMa25"),
    name: keyOf("rule.trendUp.name"),
    script: "import primary jquants.equity.daily as s\nuniverse(market_in(111,112))\n\nma25 = rolling_mean(s.adj_close, 25)\nma75 = rolling_mean(s.adj_close, 75)\ntrend_up = ma25 > ma75\n\nentry(trend_up, s.volume > 100000)\nexit(s.adj_close < ma25)\n",
  },
  {
    id: "high-momentum",
    purpose: keyOf("rule.purpose.trend"),
    title: keyOf("rule.highMomentum.title"),
    buy: keyOf("rule.highMomentum.buy"),
    sell: keyOf("rule.highMomentum.sell"),
    name: keyOf("rule.highMomentum.name"),
    script: "$n:20\nimport primary jquants.equity.daily as s\n\n# 250日高値の95%以上にある銘柄を、直近の上がり方の順位で選ぶ\nentry(s.adj_close / rolling_max(s.adj_close, 250) >= 0.95, score = rank(pct_change(s.adj_close, $n)), threshold = 0.8)\nexit_held(position.bars_held >= $n, s.close < position.entry_price * 0.93)\n",
  },
  {
    id: "rising-lows",
    purpose: keyOf("rule.purpose.reversal"),
    title: keyOf("rule.risingLows.title"),
    buy: keyOf("rule.risingLows.buy"),
    sell: keyOf("rule.risingLows.sell"),
    name: keyOf("rule.risingLows.name"),
    script: "import primary jquants.equity.daily as s\n\nvalley = lag(s.adj_close, 5) < lag(rolling_min(s.adj_close, 5), 6) & lag(s.adj_close, 5) <= rolling_min(s.adj_close, 5)\nlow = value_when(valley, lag(s.adj_close, 5), start=first)\nlow_before = value_when(valley, lag(s.adj_close, 5), start=first, nth=2)\n\nentry(valley, low > low_before)\nexit(s.adj_close < low)\n",
  },
  {
    id: "atr-stop",
    purpose: keyOf("rule.purpose.stop"),
    title: keyOf("rule.atrStop.title"),
    buy: keyOf("rule.atrStop.buy"),
    sell: keyOf("rule.atrStop.sell"),
    name: keyOf("rule.atrStop.name"),
    script: "import primary jquants.equity.daily as s\n\ntrue_range = max(s.high - s.low, max(abs(s.high - lag(s.close, 1)), abs(s.low - lag(s.close, 1))))\natr = wilder_mean(true_range, 14, start=first)\ngrown = rolling_mean(s.adj_close, 25) > rolling_mean(s.adj_close, 75)\nwidth = if(grown, 3, 1.5)\n\nentry(s.volume > 100000)\nexit_held(s.close < position.entry_price - width * atr)\n",
  },
];
export const RULE_TYPES: RuleType[] = DEFS.map(typeOf);

/** The description saved with a type: what it buys and sells, and that it is an example, not a measured result. */
export const ruleTypeDescription = (type: RuleType) => t("rule.description", { buy: type.buy, sell: type.sell });

/** The type a script is, when it is the type's script as it stands (not a look-alike); undefined for any other script. */
export const ruleTypeOf = (script: string): RuleType | undefined => RULE_TYPES.find(type => type.script.trim() === script.trim());
