import { keyOf, t, type MessageKey } from "./i18n";
import type { FxOrderSettings } from "./FxOrderTicket";

/**
 * What a typed value of the manual order may be, and what is said when it is not. A value typed is never changed to fit (a size rounded to
 * 100, a pips value to 0.1): it stays as typed, with the reason and the step that is accepted beside it, and nothing is sent or saved
 * while it stands (2026-12-30: the user's line: no correcting of values the user typed, where money is involved).
 */
/**
 * What the connection says about a size (GET /api/fx/positions `limits`): the unit it moves in. The name of its field is read here and nowhere else. The screen has no limit of its own; what it does not know it does not check (the connection
 * decides, and a refusal is said as it comes, never retried with a changed value).
 */
export type SizeRule = { unit?: number };
/** The size the settings start with before anything is chosen (a start, not a limit). */
export const DEFAULT_SIZE = 100;
export function sizeRuleOf(limits?: { size_unit?: string | number | null }): SizeRule {
  const pos = (x: unknown) => { const n = typeof x === "string" && x.trim() !== "" ? Number(x) : typeof x === "number" ? x : NaN; return Number.isFinite(n) && n > 0 ? n : undefined; };
  return { unit: pos(limits?.size_unit) };
}
export const PIPS_STEP = 0.1;

export type NumKey = "size" | "boundPips" | "limitPips" | "stopPips" | "stopBars" | "stopBuffer" | "swingK" | "atrBars" | "atrMult" | "takePips" | "takeR" | "trailPips" | "trailAtrMult";
type Kind = "size" | "pips" | "pips0" | "whole" | "mult";
type Spec = { kind: Kind; min?: number; max?: number; active: (s: FxOrderSettings) => boolean };

/** The fields that carry a number, how each is read, and when the settings use it (a field that is not in use is not looked at). */
export const SPECS: Record<NumKey, Spec> = {
  size: { kind: "size", active: () => true },
  boundPips: { kind: "pips", active: s => s.entry === "MARKET" },
  limitPips: { kind: "pips0", active: s => s.entry === "IFDOCO" },
  stopPips: { kind: "pips", active: s => s.stopWay === "pips" },
  stopBars: { kind: "whole", min: 1, max: 500, active: s => s.stopWay === "low" },
  stopBuffer: { kind: "pips0", active: s => s.stopWay === "low" || s.stopWay === "swing" },
  swingK: { kind: "whole", min: 1, max: 50, active: s => s.stopWay === "swing" },
  atrBars: { kind: "whole", min: 1, max: 200, active: s => s.stopWay === "atr" || s.trailWay === "atr" },
  atrMult: { kind: "mult", active: s => s.stopWay === "atr" },
  takePips: { kind: "pips", active: s => s.takeWay === "pips" },
  takeR: { kind: "mult", active: s => s.takeWay === "r" },
  trailPips: { kind: "pips", active: s => s.trailWay === "pips" },
  trailAtrMult: { kind: "mult", active: s => s.trailWay === "atr" },
};

const onStep = (n: number, step: number) => Math.abs(n / step - Math.round(n / step)) < 1e-9;
const NUMBER = /^[+-]?(\d+\.?\d*|\.\d+)$/;
/** The digits of a number as it was typed, without the zeros that say nothing ("0200.50" is 200 and 5). Read off the text: made a number first, 200.00000000000001 is 200, and another size than the one typed would be sent. */
const digitsOf = (raw: string) => { const [whole, part = ""] = raw.replace(/^[+-]/, "").split("."); return { whole: whole.replace(/^0+/, ""), part: part.replace(/0+$/, "") }; };
/** How many digits a number holds as typed, whatever they are. */
const DIGITS = 15;
const PIPS_DIGITS = String(PIPS_STEP).split(".")[1].length;

/** Why `text` is not accepted for a field of this kind, in words (undefined: accepted). `held` is the position's size for a close. */
export function problemOf(kind: Kind, text: string, o: { min?: number; max?: number; held?: number; rule?: SizeRule; needUnit?: boolean } = {}): string | undefined {
  const raw = text.trim();
  if (raw === "") return t("fxo.in.empty");
  if (!NUMBER.test(raw)) return t("fxo.in.nan", { value: text });
  const n = Number(raw), typed = digitsOf(raw);
  const tooLong = typed.whole.length + typed.part.length > DIGITS ? t("fxo.in.digits", { value: text, max: DIGITS }) : undefined;
  switch (kind) {
    case "size": {
      const unit = o.rule?.unit;
      if (typed.part !== "" || n < 1) return t("fxo.in.sizeWhole", { value: text });
      if (tooLong) return tooLong;
      // A size is sent only in a unit the connection has said: with none read, no guess is made (1 would let 150 through to be refused),
      // and only the whole position (the size of the close is the position's own) goes.
      if (unit === undefined && o.needUnit && n !== o.held) return t("fxo.in.sizeNoUnit");
      if (unit !== undefined && !(Number.isInteger(unit) ? n % unit === 0 : onStep(n, unit)) && n !== o.held) return t("fxo.in.sizeUnit", { value: text, unit });
      if (o.held !== undefined) return n <= o.held ? undefined : t("fxo.in.sizeHeld", { value: text, held: o.held });
      return undefined;
    }
    case "pips": return n > 0 && typed.part.length <= PIPS_DIGITS ? tooLong : t("fxo.in.pips", { value: text, step: PIPS_STEP });
    case "pips0": return n >= 0 && typed.part.length <= PIPS_DIGITS ? tooLong : t("fxo.in.pips0", { value: text, step: PIPS_STEP });
    case "whole": return typed.part === "" && n >= (o.min ?? 1) && n <= (o.max ?? Infinity) ? undefined : t("fxo.in.whole", { value: text, min: o.min ?? 1, max: o.max ?? "" });
    case "mult": return n > 0 ? tooLong : t("fxo.in.mult", { value: text });
  }
}

const LABELS: Record<NumKey, MessageKey> = {
  size: keyOf("fxo.f.size"), boundPips: keyOf("fxo.f.boundPips"), limitPips: keyOf("fxo.f.limitPips"), stopPips: keyOf("fxo.f.stopPips"), stopBars: keyOf("fxo.f.stopBars"),
  stopBuffer: keyOf("fxo.f.stopBuffer"), swingK: keyOf("fxo.f.swingK"), atrBars: keyOf("fxo.f.atrBars"), atrMult: keyOf("fxo.f.atrMult"), takePips: keyOf("fxo.f.takePips"),
  takeR: keyOf("fxo.f.takeR"), trailPips: keyOf("fxo.f.trailPips"), trailAtrMult: keyOf("fxo.f.trailAtrMult"),
};

/** The text of a field as the settings hold it (nothing for a value not set). */
export const textOf = (s: FxOrderSettings, key: NumKey): string => { const v = s[key]; return v === undefined ? "" : String(v); };

/** Why a field of the settings is not accepted, as the text stands (`text`, else what the settings hold); undefined for a field not in use. */
export function fieldProblem(s: FxOrderSettings, key: NumKey, text = textOf(s, key), rule?: SizeRule): string | undefined {
  const spec = SPECS[key];
  return spec.active(s) ? problemOf(spec.kind, text, { ...spec, rule }) : undefined;
}

/** The fields in use whose values the settings hold but the order does not accept (a saved value is shown as it is, never replaced). */
export function settingsProblems(s: FxOrderSettings, rule?: SizeRule): { key: NumKey; label: string; text: string }[] {
  return (Object.keys(SPECS) as NumKey[]).flatMap(key => {
    const text = fieldProblem(s, key, textOf(s, key), rule);
    return text ? [{ key, label: t(LABELS[key]), text }] : [];
  });
}
