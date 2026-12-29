#!/usr/bin/env node
// Check a running public demo (docs/spec/runtime.md 1.6.3) from the outside.
// Usage: node deploy/web-demo/check.mjs <base URL> [--expect-build-id <commit>]
//   local container:  node deploy/web-demo/check.mjs http://127.0.0.1:8080
//   --expect-build-id: the commit (40 digits) the demo is meant to be built from. `/api/alive` has to say it; another
//   build_id (a demo built from another tree, or labelled `rehearsal`) is a failure. Without it the build_id is only shown.
//   Exit: 0 all passed, 1 something failed.
// CHECK_AUTHORIZATION, when set, is sent as the Authorization header of every call
// (whether IAP takes a token this way is not confirmed).
// Reads and runs unsaved trials only: it saves nothing and touches no account.
import { pathToFileURL } from "node:url";

const COMMIT = /^[0-9a-f]{40}$/;

/** `<base URL> [--expect-build-id <commit>]` as the command line gives it: `{base, expectBuildId}`, or `{error}`. */
export function parseArgs(argv) {
  let base = "";
  let expectBuildId;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--expect-build-id") {
      if (i + 1 >= argv.length) return { error: "--expect-build-id needs a commit" };
      expectBuildId = argv[++i];
      if (!COMMIT.test(expectBuildId)) return { error: `--expect-build-id ${expectBuildId} is not a 40-digit commit` };
    } else if (a.startsWith("--")) return { error: `unknown option ${a} (usage: node check.mjs <base URL> [--expect-build-id <commit>])` };
    else if (base === "") base = a.replace(/\/$/, "");
    else return { error: `a second address ${a}` };
  }
  if (!base) return { error: "usage: node check.mjs <base URL> [--expect-build-id <commit>]" };
  return { base, expectBuildId };
}

/** What `/api/alive` says of the build, against the commit it is meant to be: `{ok, text}`. `expected` undefined: shown, not compared. */
export async function checkBuildId(call, expected) {
  let actual = null;
  try {
    const r = await call("/api/alive");
    if (r.status === 200) actual = (await r.json()).build_id ?? null;
  } catch {
    actual = null;
  }
  if (expected === undefined) return { ok: true, text: `build_id ${actual ?? "(not read)"} (not compared: no --expect-build-id)`, shown: true };
  if (actual === expected) return { ok: true, text: `build_id ${actual} is the one expected` };
  return { ok: false, text: `build_id ${actual ?? "(not read)"}; ${expected} was expected` };
}

/** The whole check of the demo itself. `auth` is the headers every call carries (a token, or none). Returns how many failed. */
export async function checkDemo(base, auth = {}, { expectBuildId } = {}) {
  let failed = 0;
  const say = (ok, what) => {
    if (!ok) failed += 1;
    console.log(`${ok ? "ok  " : "NG  "} ${what}`);
  };
  const call = (path, init = {}) =>
    fetch(base + path, { ...init, headers: { "content-type": "application/json", ...auth, ...init.headers } });

  // 1. Starting: 503 PUBLIC_DEMO_STARTING with Retry-After until the 30 days of history are in.
  const t0 = Date.now();
  let starting = 0;
  let trialWhileStarting = null;
  let health;
  for (;;) {
    health = await call("/api/health").catch(() => null);
    if (health?.status === 200) break;
    if (health?.status === 503 && health.headers.get("retry-after")) {
      starting += 1;
      // A trial during the import would read too few bars: it must be turned away too.
      if (trialWhileStarting === null) {
        const r = await call("/api/qql/run", { method: "POST", body: JSON.stringify({ query: { kind: "fx_trial" } }) });
        trialWhileStarting = r.status;
      }
    }
    if (Date.now() - t0 > 90_000) break;
    await new Promise((r) => setTimeout(r, 500));
  }
  if (trialWhileStarting !== null) say(trialWhileStarting === 503, `a trial while starting: ${trialWhileStarting}`);
  else console.log("--   the demo was ready before the first look (no trial while starting tried)");
  say(health?.status === 200, `health 200 after ${((Date.now() - t0) / 1000).toFixed(1)} s (503 with Retry-After seen ${starting} times)`);

  // 1b. The build it says it is (`/api/alive`), against the commit the caller expects.
  const built = await checkBuildId(call, expectBuildId);
  if (built.shown) console.log(`--   ${built.text}`);
  else say(built.ok, built.text);

  // 2. The demo says it is one, and the screen is served.
  const setup = await (await call("/api/setup")).json();
  say(setup.public_demo === true, "setup.public_demo is true");
  const page = await fetch(base + "/", { headers: auth });
  say(page.status === 200 && (page.headers.get("content-type") ?? "").includes("html"), `screen / ${page.status}`);
  // The page says it is the demo before its first call (build.sh): no calls the demo refuses.
  say((await page.text()).includes('name="qrp-public-demo"'), "the page carries the public demo's mark");

  // 3. Calls outside the table are refused.
  for (const [method, path, body] of [
    ["GET", "/api/accounts"],
    ["GET", "/api/setup/settings"],
    ["POST", "/api/fx/synthetic", { on: false, human_confirmed: true }],
    ["PUT", "/api/fx/watch/XTS_JPY/x/auto", {}],
    ["POST", "/api/fx/orders", {}],
    // Saving, deleting and binding are closed in the demo from on (board item 2).
    ["POST", "/api/strategies", {}],
    // The Features and the parts are read and tried, never saved or hidden.
    ["POST", "/api/features", { name: "x", source: "x", human_confirmed: true }],
    ["POST", "/api/parts", {}],
  ]) {
    const r = await call(path, { method, body: body && JSON.stringify(body) });
    say(r.status === 403, `${method} ${path} ${r.status}`);
  }

  // 3b. The invented stocks (the dist's demo/) and the sample Features are read; a formula is
  // tried over them without being kept; the currency pair is still the made-up DIG/JPY alone.
  const features = await (await call("/api/features")).json();
  say((features.features ?? []).length > 0, `sample Features listed: ${(features.features ?? []).length}`);
  const context = await (await call("/api/features/context")).json();
  say(context.demo === true && (context.context?.instruments ?? []).length > 0, `the invented stocks: ${(context.context?.instruments ?? []).length}`);
  const pairs = await (await call("/api/fx/pairs")).json();
  say(
    (pairs.pairs ?? []).filter((p) => p.held).map((p) => p.pair).join() === "XTS_JPY",
    `the pairs held: ${(pairs.pairs ?? []).filter((p) => p.held).map((p) => p.pair).join()}`,
  );
  const target = (context.context?.instruments ?? [])[0];
  const previewed = await call("/api/features/preview", {
    method: "POST",
    body: JSON.stringify({
      source: "$Window:20\ninput primary s: equity_bar\n\npct_change(s.adj_close,$Window)",
      parameters: {}, from: context.context?.sessions?.at(-60), to: context.context?.last,
      target: { kind: "instrument", id: target?.instrument_id },
    }),
  });
  say(previewed.status === 200 && ((await previewed.json()).points ?? []).length > 0, `a formula tried over the stocks: ${previewed.status}`);
  const parts = await call("/api/parts");
  say(parts.status === 200, `parts read: ${parts.status}`);

  // 4. Unsaved trials: the same question gives the same answer, alone and side by side.
  const day = (d) => new Date(Date.now() - d * 86_400_000).toISOString().slice(0, 10);
  // Whole UTC days, so that two checks on the same day ask the same question.
  const from = day(21);
  const to = day(1);
  const trial = async (fast, slow) => {
    const f = `rolling_mean(m.close, ${fast})`;
    const s = `rolling_mean(m.close, ${slow})`;
    const query = {
      kind: "fx_trial", asset: "synth.fx.xtsjpy.m1", frame: "m5", from, to,
      long: { entry: `${f} > ${s} & lag(${f}, 1) <= lag(${s}, 1)`, exit: `${f} < ${s}` },
      slippage_bps: 0,
    };
    const t = Date.now();
    const r = await call("/api/qql/run", { method: "POST", body: JSON.stringify({ query }) });
    const a = await r.json();
    return { status: r.status, ms: Date.now() - t, digest: a.result_digest, trades: a.total_rows, bars: a.bars_in_period, kept: a.demo?.kept };
  };
  const one = await trial(5, 20);
  say(one.status === 200 && one.trades > 0 && one.kept === false, `trial (5,20): ${one.trades} trades, ${one.bars} bars, ${one.ms} ms, kept ${one.kept}`);
  const [a, b] = await Promise.all([trial(5, 20), trial(10, 40)]);
  say(a.digest === one.digest, `the same trial side by side gives the same digest (${String(one.digest).slice(0, 8)})`);
  say(b.status === 200 && b.digest !== one.digest, `another trial side by side: ${b.trades} trades, ${b.ms} ms`);

  console.log(`digests ${from}..${to} (5,20)=${String(one.digest).slice(0, 16)} (10,40)=${String(b.digest).slice(0, 16)}`);
  console.log(failed ? `${failed} failed` : "all ok");
  return failed;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const parsed = parseArgs(process.argv.slice(2));
  if (parsed.error) {
    console.error(parsed.error);
    process.exit(2);
  }
  const auth = process.env.CHECK_AUTHORIZATION ? { authorization: process.env.CHECK_AUTHORIZATION } : {};
  process.exit((await checkDemo(parsed.base, auth, { expectBuildId: parsed.expectBuildId })) ? 1 : 0);
}
