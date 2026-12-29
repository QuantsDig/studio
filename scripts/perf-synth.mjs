#!/usr/bin/env node
// Measures the FX path with the synthetic synth-perf provider, in a home of its own.
//
// `run` makes (or reuses) a separate home whose data root carries the SHOWCASE mark, puts
// synth-perf there (examples/provider-synth-fx --perf), starts a Service of that home on its
// own port, approves the provider, binds a stage-2 account, starts listening (a history
// fetch with the terms confirmed), records the ticks (fx_ticks), presses a market order every
// few seconds, stops after the minutes asked, and prints the timings: counts and ms only.
// `summary` prints the same table from a data root that was already run.
//
// It never touches the user's own home: it refuses the home of QUANTSDIG_HOME / QRP_HOME /
// ~/.qrp-rs, a data root with data and no SHOWCASE mark, and the ports of the production
// Service (8000) and of the showcase one (8302). The hub refuses a synthetic provider in a
// data root without the mark as well (provider.md, `synthetic`).
//
//   node scripts/perf-synth.mjs run --home DIR --release DIR [--provider BIN] [--demo BIN]
//        [--port 8411] [--minutes 5] [--tick-ms 100] [--fill-ms 0] [--orders-every 10]
//        [--pairs USD_JPY,EUR_JPY]
//   node scripts/perf-synth.mjs summary --data DIR [--since MS]
//
// --release: a folder with `quantsdig`, its `BUILD_ID` and `web/` (a dist's, or one made by
// hand around a built binary). --provider: the qrp-provider-synth-fx binary; without it the
// release's own `quantsdig __provider synth-fx` is started (the same code). --demo: the
// make_demo example of qrp-data, needed only when the home has no data root yet.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.dirname(here);

/** Ports that belong to the user's own Services. */
export const TAKEN_PORTS = [8000, 8302];

/** The `*_ms` fields of an `fx_order` log line that the table shows. */
export const ORDER_FIELDS = [
  ["at_send.tick_to_sent_ms", "刻み→注文を送る"],
  ["at_send.tick_to_fill_seen_ms", "刻み→約定を見る"],
  ["at_send.source_tick_to_broker_fill_ms", "元の刻み→取引先の約定"],
  ["press_to_ack_ms", "押す→受け付け"],
  ["provider_round_trip_ms", "プロバイダーの往復"],
  ["provider_lookup_ms", "プロバイダーの照会"],
];

/** Why `home` must not be used, or null. `env` is the environment to judge by. */
export function refusal(home, port, env = process.env) {
  const abs = path.resolve(home);
  const own = [env.QUANTSDIG_HOME, env.QRP_HOME, env.HOME && path.join(env.HOME, ".qrp-rs")]
    .filter(Boolean)
    .map((p) => path.resolve(p));
  for (const p of own) {
    if (abs === p || abs.startsWith(p + path.sep) || p.startsWith(abs + path.sep)) {
      return `${abs} は普段の home (${p}) と重なる。別の folder を指す`;
    }
  }
  const data = path.join(abs, "data");
  if (fs.existsSync(data) && fs.readdirSync(data).length > 0) {
    if (!fs.existsSync(path.join(data, "SHOWCASE"))) {
      return `${data} にデータがあり SHOWCASE の印が無い(普段のデータの恐れ)。空の folder を指す`;
    }
  }
  if (TAKEN_PORTS.includes(Number(port))) {
    return `port ${port} は本番か撮影用の Service のもの`;
  }
  return null;
}

/** The value at `a.b.c` of `o`, a number, or undefined. */
function pick(o, dotted) {
  const v = dotted.split(".").reduce((x, k) => (x == null ? undefined : x[k]), o);
  return typeof v === "number" && Number.isFinite(v) ? v : undefined;
}

/** Count, median, p95, p99 and max of `xs` (nearest rank), or the count alone when empty. */
export function stats(xs) {
  const s = [...xs].sort((a, b) => a - b);
  const n = s.length;
  if (n === 0) return { n };
  const rank = (q) => s[Math.min(n - 1, Math.max(0, Math.ceil(q * n) - 1))];
  return { n, p50: rank(0.5), p95: rank(0.95), p99: rank(0.99), max: s[n - 1] };
}

function ndjson(file) {
  const out = [];
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    if (!line.trim()) continue;
    try {
      out.push(JSON.parse(line));
    } catch {
      // A line cut by a stop mid-write is left out.
    }
  }
  return out;
}

function filesUnder(dir, ext) {
  if (!fs.existsSync(dir)) return [];
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .flatMap((e) => {
      const p = path.join(dir, e.name);
      if (e.isDirectory()) return filesUnder(p, ext);
      return e.name.endsWith(ext) ? [p] : [];
    })
    .sort();
}

/** The timings of a data root from `since` (UTC ms) on: rows of [label, stats]. */
export function summarize(dataRoot, since = 0) {
  const orders = filesUnder(path.join(dataRoot, "fx", "log"), ".ndjson")
    .flatMap(ndjson)
    .filter((e) => e.event === "fx_order" && (e.at ?? 0) >= since);
  const states = {};
  for (const e of orders) {
    const s = e.fill_seen ? "約定を見た" : "約定を見ていない";
    states[s] = (states[s] ?? 0) + 1;
  }
  const rows = ORDER_FIELDS.map(([field, label]) => [
    `注文: ${label}`,
    stats(orders.map((e) => pick(e, field)).filter((v) => v !== undefined)),
  ]);
  const received = [];
  const sent = [];
  const hop = [];
  const pairs = new Set();
  for (const file of filesUnder(path.join(dataRoot, "fx", "ticks"), ".ndjson")) {
    for (const row of ndjson(file)) {
      if (!Array.isArray(row) || row[0] < since) continue;
      pairs.add(path.basename(path.dirname(file)));
      const [, r, s] = row;
      if (typeof r === "number") received.push(r);
      if (typeof s === "number") sent.push(s);
      if (typeof r === "number" && typeof s === "number") hop.push(r - s);
    }
  }
  rows.push(["刻み: 元の時刻→Service が受け取る", stats(received)]);
  rows.push(["刻み: 元の時刻→プロバイダーが送る", stats(sent)]);
  rows.push(["刻み: プロバイダーが送る→Service が受け取る", stats(hop)]);
  return { rows, orders: orders.length, states, pairs: [...pairs].sort() };
}

/** The table of `summarize` as Markdown. */
export function table(sum) {
  const cell = (v) => (v === undefined ? "-" : String(v));
  const lines = [
    "| 区間 | 件数 | 中央値 ms | 95% ms | 99% ms | 最大 ms |",
    "|---|---:|---:|---:|---:|---:|",
    ...sum.rows.map(
      ([label, s]) =>
        `| ${label} | ${s.n} | ${cell(s.p50)} | ${cell(s.p95)} | ${cell(s.p99)} | ${cell(s.max)} |`,
    ),
  ];
  const states = Object.entries(sum.states)
    .map(([k, v]) => `${k} ${v}`)
    .join("、");
  lines.push("", `注文 ${sum.orders} 件(${states || "なし"})、刻みの通貨ペア ${sum.pairs.length}`);
  return lines.join("\n");
}

function args(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith("--")) out[a.slice(2)] = argv[++i];
    else out._.push(a);
  }
  return out;
}

/** `YYYY-MM-DDTHH:MM:00Z`, the form the history request asks for. */
const minute = (ms) => new Date(ms).toISOString().slice(0, 17) + "00Z";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function api(port) {
  return async (method, p, body) => {
    const res = await fetch(`http://127.0.0.1:${port}${p}`, {
      method,
      headers: body ? { "Content-Type": "application/json" } : {},
      body: body ? JSON.stringify(body) : undefined,
    });
    const text = await res.text();
    let json;
    try {
      json = JSON.parse(text);
    } catch {
      json = { text };
    }
    if (!res.ok) throw new Error(`${method} ${p}: ${res.status} ${text.slice(0, 300)}`);
    return json;
  };
}

async function answers(port) {
  try {
    await fetch(`http://127.0.0.1:${port}/api/accounts`);
    return true;
  } catch {
    return false;
  }
}

/** The Service this script started, stopped on Ctrl-C as well. */
let current = null;
process.on("SIGINT", () => {
  if (current && current.exitCode === null) current.kill("SIGTERM");
  process.exit(130);
});

function start(o) {
  const log = fs.openSync(path.join(o.home, "run", "perf-service.log"), "a");
  const child = spawn(path.join(o.release, "quantsdig"), ["__service", o.home, String(o.port)], {
    cwd: o.release,
    stdio: ["ignore", log, log],
  });
  current = child;
  return child;
}

async function up(o) {
  const child = start(o);
  for (let i = 0; i < 100; i++) {
    if (await answers(o.port)) return child;
    if (child.exitCode !== null) break;
    await sleep(200);
  }
  child.kill();
  throw new Error(`Service が立たない(${path.join(o.home, "run", "perf-service.log")} を見る)`);
}

async function down(child) {
  if (child.exitCode !== null) return;
  child.kill("SIGTERM");
  for (let i = 0; i < 50 && child.exitCode === null; i++) await sleep(100);
  if (child.exitCode === null) child.kill("SIGKILL");
}

/** How the provider is started: the binary given, else the release's own hidden command. */
export function providerCommand(o) {
  return o.provider
    ? [path.resolve(o.provider)]
    : [path.join(path.resolve(o.release), "quantsdig"), "__provider", "synth-fx"];
}

function placeProvider(o) {
  const decl = JSON.parse(
    fs.readFileSync(path.join(repo, "examples", "provider-synth-fx", "perf", "provider.json"), "utf8"),
  );
  decl.command = {
    ...decl.command,
    unix: [...providerCommand(o), "--perf", "--tick-ms", String(o.tickMs), "--fill-ms", String(o.fillMs)],
  };
  const dir = path.join(o.home, "data", "providers", decl.name);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, "provider.json"), JSON.stringify(decl, null, 2) + "\n");
  return decl.name;
}

async function run(a) {
  const o = {
    home: path.resolve(a.home ?? ""),
    release: path.resolve(a.release ?? ""),
    provider: a.provider,
    port: Number(a.port ?? 8411),
    minutes: Number(a.minutes ?? 5),
    tickMs: Number(a["tick-ms"] ?? 100),
    fillMs: Number(a["fill-ms"] ?? 0),
    every: Number(a["orders-every"] ?? 10),
    pairs: (a.pairs ?? "USD_JPY,EUR_JPY").split(","),
  };
  if (!a.home || !a.release) throw new Error("--home, --release が要る");
  const why = refusal(o.home, o.port);
  if (why) throw new Error(why);
  if (await answers(o.port)) throw new Error(`port ${o.port} で既に何かが答えている`);
  const data = path.join(o.home, "data");
  if (!fs.existsSync(path.join(data, "SHOWCASE"))) {
    if (!a.demo) throw new Error("data root が無い: --demo に make_demo を渡す");
    execFileSync(a.demo, ["--showcase", data], { stdio: "inherit" });
  }
  fs.mkdirSync(path.join(o.home, "run"), { recursive: true });
  const name = placeProvider(o);
  const q = api(o.port);

  let svc = await up(o);
  try {
    const listed = await q("GET", "/api/providers");
    const me = (listed.providers ?? listed).find((p) => p.name === name);
    if (!me) throw new Error(`${name} が一覧に無い`);
    if (me.approved_fingerprint !== me.fingerprint) {
      await q("POST", `/api/providers/${name}/approve`, {
        human_confirmed: true,
        fingerprint: me.fingerprint,
      });
    }
    const accounts = await q("GET", "/api/accounts");
    let acct = (accounts.accounts ?? accounts).find((x) => x.provider === name);
    if (!acct) {
      acct = await q("POST", "/api/accounts", {
        human_confirmed: true,
        name: "perf",
        provider: name,
        account: name,
        currency: "JPY",
        stage: 2,
      });
      acct = acct.account ?? acct;
    }
    // The hello stage is fixed when the provider starts: the stage-2 account takes effect
    // from the next start of the Service.
    await down(svc);
    svc = await up(o);
    const now = Math.floor(Date.now() / 60_000) * 60_000;
    await q("POST", `/api/providers/${name}/history`, {
      market: "FX",
      id: "fx.m1",
      symbol: o.pairs[0],
      from: minute(now - 3600_000),
      to: minute(now),
      fetch: true,
      human_confirmed: true,
      terms_confirmed: true,
    });
    await q("PUT", "/api/fx/ticks/capture", { human_confirmed: true, pairs: o.pairs });
    const since = Date.now();
    console.error(`測る: ${o.minutes} 分、刻み ${o.tickMs}ms、注文 ${o.every} 秒おき`);
    const until = since + o.minutes * 60_000;
    let side = "BUY";
    let placed = 0;
    while (Date.now() < until) {
      if (o.every > 0) {
        const pair = o.pairs[placed % o.pairs.length];
        try {
          const plan = await q("POST", "/api/fx/orders", {
            account: acct.account_id,
            dry_run: true,
            action: "open",
            pair,
            side,
            size: "1",
            kind: "MARKET",
            bound_pips: "5",
          });
          await q("POST", "/api/fx/orders", { plan_id: plan.plan_id, human_confirmed: true });
        } catch (e) {
          console.error(`注文: ${e.message}`);
        }
        placed++;
        side = side === "BUY" ? "SELL" : "BUY";
      }
      await sleep(Math.max(1, o.every || 5) * 1000);
    }
    await q("PUT", "/api/fx/ticks/capture", { human_confirmed: true, stop: true }).catch(() => {});
    await sleep(500);
    const sum = summarize(data, since);
    const out = table(sum);
    fs.writeFileSync(
      path.join(o.home, "run", `perf-${new Date(since).toISOString().replace(/[:.]/g, "-")}.json`),
      JSON.stringify({ since, settings: o, ...sum }, null, 2) + "\n",
    );
    console.log(out);
  } finally {
    await down(svc);
  }
}

async function main(argv) {
  const a = args(argv);
  switch (a._[0]) {
    case "run":
      return run(a);
    case "summary": {
      if (!a.data) throw new Error("--data が要る");
      return console.log(table(summarize(path.resolve(a.data), Number(a.since ?? 0))));
    }
    default:
      throw new Error("使い方: perf-synth.mjs run|summary(先頭の注釈を見る)");
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((e) => {
    console.error(`perf-synth: ${e.message}`);
    process.exit(1);
  });
}
