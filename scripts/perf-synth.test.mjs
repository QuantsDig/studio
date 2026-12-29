import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { providerCommand, refusal, stats, summarize, table } from "./perf-synth.mjs";
import { tmpDir } from "./test-tmp.mjs";

test("the user's own home, a data root without the mark and the taken ports are refused", () => {
  const base = tmpDir("perf-synth-");
  const env = { HOME: base, QUANTSDIG_HOME: path.join(base, "prod") };
  assert.match(refusal(path.join(base, ".qrp-rs"), 8411, env), /普段の home/);
  assert.match(refusal(path.join(base, "prod"), 8411, env), /普段の home/);
  assert.match(refusal(path.join(base, "prod", "x"), 8411, env), /普段の home/);
  assert.match(refusal(base, 8411, env), /普段の home/);
  const other = path.join(base, "other");
  fs.mkdirSync(path.join(other, "data"), { recursive: true });
  fs.writeFileSync(path.join(other, "data", "queue.json"), "{}");
  assert.match(refusal(other, 8411, env), /SHOWCASE/);
  fs.writeFileSync(path.join(other, "data", "SHOWCASE"), "");
  assert.equal(refusal(other, 8411, env), null);
  assert.match(refusal(other, 8000, env), /port 8000/);
  assert.match(refusal(other, 8302, env), /port 8302/);
  assert.equal(refusal(path.join(base, "fresh"), 8411, env), null);
});

test("without a provider binary the release's own hidden command is started", () => {
  assert.deepEqual(providerCommand({ release: "/r", provider: undefined }), [
    path.resolve("/r", "quantsdig"),
    "__provider",
    "synth-fx",
  ]);
  assert.deepEqual(providerCommand({ release: "/r", provider: "/p/bin" }), [path.resolve("/p/bin")]);
});

test("stats takes the nearest rank", () => {
  assert.deepEqual(stats([]), { n: 0 });
  const xs = Array.from({ length: 100 }, (_, i) => 100 - i);
  assert.deepEqual(stats(xs), { n: 100, p50: 50, p95: 95, p99: 99, max: 100 });
  assert.deepEqual(stats([7]), { n: 1, p50: 7, p95: 7, p99: 7, max: 7 });
});

test("the summary reads the orders and the ticks from the start on", () => {
  const data = tmpDir("perf-synth-data-");
  fs.mkdirSync(path.join(data, "fx", "log"), { recursive: true });
  const order = (at, ms) =>
    JSON.stringify({
      event: "fx_order",
      at,
      fill_seen: at,
      at_send: { tick_to_sent_ms: ms },
      press_to_ack_ms: 2,
    });
  fs.writeFileSync(
    path.join(data, "fx", "log", "2026-12-15.ndjson"),
    [order(50, 999), order(100, 10), order(200, 30), '{"event":"fx_live_listen","at":150}', "{cut"].join(
      "\n",
    ) + "\n",
  );
  fs.mkdirSync(path.join(data, "fx", "ticks", "USD_JPY"), { recursive: true });
  fs.writeFileSync(
    path.join(data, "fx", "ticks", "USD_JPY", "2026-12-15.ndjson"),
    ['[90,5,1,"1","2"]', '[100,5,1,"1","2"]', '[110,9,null,"1","2"]'].join("\n") + "\n",
  );
  const sum = summarize(data, 100);
  assert.equal(sum.orders, 2);
  assert.deepEqual(sum.states, { 約定を見た: 2 });
  assert.deepEqual(sum.pairs, ["USD_JPY"]);
  const row = (label) => sum.rows.find(([l]) => l.includes(label))[1];
  assert.deepEqual(row("刻み→注文を送る"), { n: 2, p50: 10, p95: 30, p99: 30, max: 30 });
  assert.equal(row("Service が受け取る").n, 2);
  assert.equal(row("プロバイダーが送る→Service").n, 1);
  assert.equal(row("取引先の約定").n, 0);
  assert.match(table(sum), /注文 2 件\(約定を見た 2\)、刻みの通貨ペア 1/);
});
