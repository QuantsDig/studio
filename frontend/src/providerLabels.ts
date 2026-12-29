import { SHORT_NAME } from "./brand";
import { jst, type ProviderItem, type ProviderApproval, type ProviderConnection } from "./api";

/** How often the open Providers dialog reads the list again (the connection changes by itself). */
export const PROVIDER_POLL_MS = 5000;

/** Fingerprints are shown by their first 12 digits; the whole is one fold away. */
export const shortFingerprint = (fingerprint: string) => `${fingerprint.slice(0, 12)}…`;

export const approvalLabel: Record<ProviderApproval, { text: string; note?: string }> = {
  UNAPPROVED: { text: "未承認" },
  CHANGED: { text: "内容が変わりました", note: "承認したときと、ファイルが違います" },
  APPROVED: { text: "承認済み" },
};

/** 「版 X の承認を引き継ぎ」 for an approval carried over from the version before, or undefined. */
export function carriedText(p: Pick<ProviderItem, "approval" | "approval_carried">): string | undefined {
  const c = p.approval === "APPROVED" ? p.approval_carried : undefined;
  return c ? `${c.from_version ? `版 ${c.from_version}` : "前の版"}の承認を引き継ぎ` : undefined;
}

/** HH:MM:SS (JST) of a timestamp the Service sent; the full date is the `title`. */
export function clock(timestamp: string): string {
  return new Date(timestamp).toLocaleTimeString("ja-JP", { timeZone: "Asia/Tokyo", hour12: false });
}

export const clockTitle = (timestamp: string) => jst(timestamp);

/** A provider that takes an API key in its settings (gmo-fx, gmo-coin), not a login on a gateway's own screen (IB Gateway). */
const keyed = (provider: Pick<ProviderItem, "params">) => provider.params.some(p => p.kind === "secret");
/** Every secret of the provider is optional (gmo-fx 0.7.1): the market is read without one, the account and the orders need it. */
const optionalKey = (provider: Pick<ProviderItem, "params">) => keyed(provider) && provider.params.filter(p => p.kind === "secret").every(p => p.optional === true);
/** What a person does when the provider waits for them: the key in its settings, or the gateway's screen (旧番号 1625: gmo-coin takes a key). */
/** A provider with no settings that talks to an outside host (the public market data of gmo-coin, 旧番号 2171): no key to enter, no gateway to log in to. */
const keyless = (provider: Partial<Pick<ProviderItem, "params" | "hosts">>) => provider.params?.length === 0 && (provider.hosts?.length ?? 0) > 0;
const humanStep = (provider: Pick<ProviderItem, "params"> & Partial<Pick<ProviderItem, "hosts">>): string | undefined => optionalKey(provider)
  ? "口座や注文を使うときは、データ設定のこのプロバイダーの欄で、API キーと API シークレットを入れてください（相場だけなら要りません）" : keyed(provider)
  ? "データ設定のこのプロバイダーの欄で、API キーと API シークレットを入れ直してください" : keyless(provider) ? undefined : "ゲートウェイの画面で操作してください";

/** The reason codes the screen knows. An unknown code is shown as it is. */
export function reasonText(code: string, provider?: Pick<ProviderItem, "protocol"> & Partial<Pick<ProviderItem, "params" | "hosts">>): string {
  switch (code) {
    case "PROTOCOL_MISMATCH":
      return provider ? `規格の版が合いません（プロバイダー ${provider.protocol.min}〜${provider.protocol.max}）` : "規格の版が合いません";
    case "VERSION_MISMATCH": return "動いているプロバイダーの版が、承認した版と違います（止めてから始め直します）";
    case "STOP_FAILED": return "起動したプロバイダーを止められませんでした";
    case "AUTH_REQUIRED": return provider?.params && optionalKey({ params: provider.params }) ? "口座や注文の呼びに、API キーが無いか、受け付けられませんでした（相場にはキーは要りません）"
      : provider?.params && keyed({ params: provider.params }) ? "API キーが無いか、受け付けられませんでした"
      : provider && keyless(provider) ? "相手が認証を求めました（このプロバイダーに入れるキーはありません）" : "ログインが必要です";
    case "NOT_READY": return "相手の準備ができていません";
    case "SESSION_BUSY": return "ほかの接続が使っています";
    case "CONNECT": return "つながりません";
    case "LAUNCH": return "起動できません";
    case "TIMEOUT": return "答えが返りません";
    case "CLOSED":
    case "CONNECTION_LOST": return "接続が切れました";
    case "PARAM_REQUIRED": return "接続先の設定が足りません";
    case "SPEC_INVALID": return "プロバイダーの宣言を読めません";
    case "MANIFEST": return "provider.json を読めません";
    default: return code;
  }
}

/** The three links of a connection (provider.md: ①QRP↔provider, ②provider↔gateway, ③gateway↔broker), by what they join. */
export const LAYER_NAMES: Record<string, string> = { "1": `${SHORT_NAME}とプロバイダー`, "2": "プロバイダーとゲートウェイ", "3": "ゲートウェイと証券会社" };
const layerName = (n: string) => LAYER_NAMES[n] ?? `層${n}`;

/** The links that are down outside a planned cut, oldest layer first. */
export function downLayers(provider: ProviderItem): { name: string; reason?: string | null; needsHuman: boolean }[] {
  return Object.entries(provider.connection.layers ?? {})
    .filter(([, l]) => !l.up && !l.planned)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([n, l]) => ({ name: layerName(n), reason: l.reason, needsHuman: l.needs_human === true }));
}

export type ConnectionView = {
  /** The word in the Connection column; "—" when nothing is started. */
  text: string;
  /** One small line under it. */
  note?: string;
  /** Needs a look (shown with a word, never colour alone). */
  attention: boolean;
  /** Counts as connected. */
  up: boolean;
};

/** The connection as the screen says it (provider-account-flow mvp-screens §2.2). Not started while not approved. */
export function connectionView(provider: ProviderItem): ConnectionView {
  const c: ProviderConnection = provider.connection;
  if (provider.approval !== "APPROVED") return { text: "—", attention: false, up: false };
  const rx = c.last_rx_at ? `最終受信 ${clock(c.last_rx_at)}` : undefined;
  switch (c.state) {
    case "DISABLED": {
      const why = c.reason ? reasonText(c.reason.code) : undefined;
      return { text: "—", note: why, attention: c.reason?.code === "PARAM_REQUIRED", up: false };
    }
    case "CONNECTING":
    case "HANDSHAKING":
      return { text: "接続を試みています", note: `開始 ${clock(c.since)}`, attention: false, up: false };
    case "READY": {
      const cut = Object.values(c.layers ?? {}).some(l => !l.up && l.planned);
      const down = downLayers(provider);
      if (cut) return { text: "予定された切れ目", note: "プロバイダーが宣言した切れ目の中です", attention: false, up: true };
      return { text: down.length ? "一部が切れています" : "接続中", note: down.length ? `${down.map(d => `${d.name}の間`).join("・")}が切れています` : rx, attention: down.length > 0, up: true };
    }
    case "RECONNECTING":
      return { text: "再接続中", note: [`切れた ${clock(c.since)}`, rx].filter(Boolean).join("・"), attention: true, up: false };
    case "ATTENTION": {
      const why = c.reason ? reasonText(c.reason.code, provider) : "確認が必要です";
      const how = c.needs_human ? humanStep(provider) : c.retryable ? "自動で再試行します" : undefined;
      return { text: `要確認: ${why}`, note: how, attention: true, up: false };
    }
    case "FAILED": {
      const why = c.reason ? reasonText(c.reason.code, provider) : undefined;
      return { text: "切断", note: `自動では続けません${why ? `。${why}` : ""}`, attention: true, up: false };
    }
    case "STOPPED":
      return { text: "停止", attention: false, up: false };
  }
}

/** The word for one line of `doctor`: what was found, never a verdict. */
export const doctorLabel: Record<"found" | "missing" | "unknown", string> = { found: "見つかった", missing: "見つからない", unknown: "分からない" };

/** A size the declaration gave, or the plain fact that it did not. */
export function sizeText(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined) return "不明（取得時に分かる）";
  return bytes >= 1024 * 1024 ? `${(bytes / (1024 * 1024)).toFixed(1)} MB` : bytes >= 1024 ? `${Math.round(bytes / 1024)} KB` : `${bytes} B`;
}

/** Whether the connection is on (it will be asked to stop) or off (it can be asked to start). */
export const connectionOn = (state: ProviderConnection["state"]) =>
  state === "READY" || state === "CONNECTING" || state === "HANDSHAKING" || state === "RECONNECTING" || state === "ATTENTION";

/**
 * What is still lacking before the provider is connected, as one line of facts, in the order the person does it: the approval, the
 * connection settings, the preparation, then the connection itself (with the provider's word when a person must act, such as the
 * login in the broker's app). `undefined` when nothing is lacking.
 */
export function lacking(provider: ProviderItem): string | undefined {
  if (provider.approval === "UNAPPROVED") return "承認が済んでいません。";
  if (provider.approval === "CHANGED") return "承認したあとに内容が変わりました。もう一度承認してください。";
  const missing = provider.missing_params ?? [];
  if (missing.length > 0) {
    const label = (name: string) => provider.params.find(p => p.name === name)?.label ?? name;
    return `接続先の設定が足りません: ${missing.map(label).join("・")}。`;
  }
  if (provider.prepared === false) {
    const failed = provider.install?.steps.find(s => !s.ok);
    return failed ? `準備の ${failed.kind} の手順が失敗しました: ${failed.detail}` : "準備（取得と置く場所）が済んでいません。";
  }
  const c = provider.connection;
  switch (c.state) {
    case "READY": {
      const down = downLayers(provider);
      if (down.length === 0) return undefined;
      const human = down.some(d => d.needsHuman);
      const reasons = down.map(d => d.reason).filter(Boolean);
      return `${down.map(d => `${d.name}の間`).join("・")}が切れています${reasons.length ? `（${reasons.join("・")}）` : ""}。${human ? "ゲートウェイの画面でログインなどの操作が要ります。操作が済むと、そのまま戻ります。" : ""}`;
    }
    case "CONNECTING":
    case "HANDSHAKING": return "接続しています。";
    case "RECONNECTING": return "再接続しています。";
    case "STOPPED": return "止めています。「始める」で接続します。";
    case "DISABLED": return "まだ接続していません。「始める」で接続します。";
    case "ATTENTION":
    case "FAILED": {
      const why = c.reason ? reasonText(c.reason.code, provider) : "確認が必要です";
      return c.needs_human ? `人の操作が要ります（${why}）。${keyed(provider) && c.reason?.code === "AUTH_REQUIRED" ? `${humanStep(provider)}。` : ""}${c.reason?.message ? `プロバイダーの言葉: ${c.reason.message}` : ""}` : `${why}。`;
    }
  }
}

/** The connection target as one line: "127.0.0.1:4002・client id 100" (only what was saved, in the declared order). */
export function valuesSummary(provider: ProviderItem): string {
  return provider.params
    .filter(p => provider.values[p.name] !== undefined)
    .map(p => `${p.label} ${provider.values[p.name]}`)
    .join("・");
}

/** The word for a field the provider left out: a code that says "not offered" or a reason it could not be read. */
export function unavailableText(code?: string): string {
  if (code === undefined || code === "NOT_SUPPORTED" || code === "UNSUPPORTED") return "このプロバイダーは返しません";
  return `読めませんでした: ${reasonText(code)}`;
}

export const envMark: Record<string, string> = { REAL: "実口座", PAPER: "ペーパー", SIMULATED: "模擬", UNKNOWN: "環境 不明" };

export const methodLabel: Record<string, string> = { push: "更新が届く方式", poll: "取り直し", declared: "申告" };

/** A decimal string with thousands separators in its integer part (the digits are the provider's; nothing is rounded). */
export function groupDigits(value: string): string {
  const m = /^(-?)(\d+)(\.\d+)?$/.exec(value);
  return m ? `${m[1]}${m[2].replace(/\B(?=(\d{3})+(?!\d))/g, ",")}${m[3] ?? ""}` : value;
}

/** a − b for two decimal strings, exactly (no floating point): "1250000" − "1000000" = "250000". */
export function subtractDecimal(a: string, b: string): string | undefined {
  const parse = (v: string) => {
    const m = /^(-?)(\d+)(?:\.(\d+))?$/.exec(v.trim());
    return m ? { neg: m[1] === "-", int: m[2], frac: m[3] ?? "" } : undefined;
  };
  const x = parse(a), y = parse(b);
  if (!x || !y) return undefined;
  const scale = Math.max(x.frac.length, y.frac.length);
  const scaled = (p: NonNullable<typeof x>) => (p.neg ? -1n : 1n) * BigInt(p.int + p.frac.padEnd(scale, "0"));
  const diff = scaled(x) - scaled(y);
  const digits = (diff < 0n ? -diff : diff).toString().padStart(scale + 1, "0");
  const int = digits.slice(0, digits.length - scale);
  const frac = digits.slice(digits.length - scale).replace(/0+$/, "");
  return `${diff < 0n ? "-" : ""}${int}${frac ? `.${frac}` : ""}`;
}
