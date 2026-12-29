import { useSyncExternalStore } from "react";
import { keyOf, type MessageKey } from "./i18n";
import type { CryptoSymbols, FxPairRow, ProviderItem, Snapshot } from "./api";

/**
 * The screens that open as the data they work on comes in (user 2026-12-08: 「プロバイダーに応じたものでアンロックしていく…GMO未契約なら
 * 為替が出ない」). A screen is tied to a kind of data, never to a named provider (no premise that depends on wording is built
 * in): any provider that declares the kind opens it, and data already kept opens it too, so a screen never closes on data the person has.
 *
 * - `fx`: bars of currency pairs. Open when a pair has bars kept, or an approved provider declares the FX market (`spec.markets`).
 * - `accounts`: a provider's accounts to bind a budget to. Open when an approved provider declares an account feature (`spec.capabilities`:
 *   accounts.list, account.balance, account.positions or orders.list), so a provider of data alone does not open it. One whose declaration is not read yet (never connected) counts, as it did before.
 *
 * - `jp`: the Japanese daily bars (分析指標・運用・レポート work on them). Open on the demo (its synthetic bars) and when real ones are
 *   held (`GET /api/setup` `data_kinds.jp_equity`, data.md 2.3); a Service that does not say counts as holding them, as before.
 *
 * - `crypto`: bars of crypto symbols (/crypto, the user 2026-12-13). Open when a symbol has bars kept, or an approved provider declares the
 *   CRYPTO market. Shut before any answer (a screen nobody had before: it does not show to everyone while the menu loads).
 *
 * Strategy, 部品 and 前提とルール serve both markets and are always shown.
 */
export type DataKind = "fx" | "accounts" | "jp" | "crypto";
export type DataKinds = Record<DataKind, boolean>;

/** Before any answer: everything shown (what the menu showed before this change), so nothing the person uses goes missing while it loads. */
export const ALL_OPEN: DataKinds = { fx: true, accounts: true, jp: true, crypto: false };

const ACCOUNT_FEATURES = ["accounts.list", "account.balance", "account.positions", "orders.list"];
/** A provider that may read accounts: it declares an account feature, or its declaration is not read yet (as `accounts` above). */
export const readsAccounts = (p: Pick<ProviderItem, "spec">) => !p.spec || p.spec.capabilities.some(c => ACCOUNT_FEATURES.includes(c));

export function dataKindsOf(providers: ProviderItem[] | undefined, pairs: FxPairRow[] | undefined, crypto?: CryptoSymbols): Omit<DataKinds, "jp"> {
  const approved = (providers ?? []).filter(p => p.approval === "APPROVED");
  return {
    fx: (pairs ?? []).some(p => p.held != null) || approved.some(p => (p.spec?.markets ?? []).includes("FX")),
    crypto: (crypto?.pairs ?? []).some(s => (s.held?.minutes ?? 0) > 0) || approved.some(p => (p.spec?.markets ?? []).includes("CRYPTO")),
    accounts: approved.some(readsAccounts),
  };
}

/** Each screen that waits for a kind of data: its address, its name in the menu, and what brings the data, in words of the kind. */
export const LOCKED_SCREENS: { href: string; name: MessageKey; kind: DataKind; brings: MessageKey }[] = [
  { href: "/fx", name: keyOf("shell.nav.fx"), kind: "fx", brings: keyOf("shell.brings.fx") },
  { href: "/crypto", name: keyOf("shell.nav.crypto"), kind: "crypto", brings: keyOf("shell.brings.crypto") },
  { href: "/accounts", name: keyOf("shell.nav.accounts"), kind: "accounts", brings: keyOf("shell.brings.accounts") },
  { href: "/features", name: keyOf("shell.nav.features"), kind: "jp", brings: keyOf("shell.brings.jp") },
  { href: "/operations", name: keyOf("shell.nav.operations"), kind: "jp", brings: keyOf("shell.brings.jp") },
  { href: "/report", name: keyOf("shell.nav.report"), kind: "jp", brings: keyOf("shell.brings.jp") },
];

/** Whether a menu address is shown under these kinds (an address no kind holds back is always shown). */
export const shown = (kinds: DataKinds, href: string) => {
  const locked = LOCKED_SCREENS.find(s => s.href === href);
  return !locked || kinds[locked.kind];
};

// The kinds as the app last read them, for the screens other than the menu (the data settings list what is still to come).
let current: DataKinds = ALL_OPEN;
const listeners = new Set<() => void>();
export function setDataKinds(kinds: DataKinds) {
  if (kinds.fx === current.fx && kinds.accounts === current.accounts && kinds.jp === current.jp && kinds.crypto === current.crypto) return;
  current = kinds;
  listeners.forEach(l => l());
}
export function useDataKinds(): DataKinds {
  return useSyncExternalStore(l => { listeners.add(l); return () => { listeners.delete(l); }; }, () => current);
}

/** Real currency bars held and no Japanese daily bars (/api/setup `data_kinds`): a person who uses only currencies. */
export const fxOnly = (snapshot: Pick<Snapshot, "demo" | "data_kinds">) => !snapshot.demo && snapshot.data_kinds?.fx === true && snapshot.data_kinds.jp_equity === false;
