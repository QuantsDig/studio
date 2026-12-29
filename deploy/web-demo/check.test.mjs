// node --test deploy/web-demo/check.test.mjs — the build_id of `check.mjs --expect-build-id` and its arguments (no demo is started).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import http from "node:http";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { checkBuildId, parseArgs } from "./check.mjs";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "check.mjs");
const COMMIT = "0123456789abcdef0123456789abcdef01234567";
const OTHER = "f".repeat(40);

/** A small server that answers /api/alive as a demo would (`body` null: it answers 404). */
async function alive(body) {
  const server = http.createServer((req, res) => {
    if (req.url === "/api/alive" && body !== null) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(body));
    } else {
      res.writeHead(404);
      res.end();
    }
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${server.address().port}`;
  return { base, call: (p) => fetch(base + p), close: () => new Promise((r) => server.close(r)) };
}

test("the arguments: an address, and --expect-build-id with a 40-digit commit; anything else is refused", () => {
  assert.deepEqual(parseArgs(["http://127.0.0.1:8080/"]), { base: "http://127.0.0.1:8080", expectBuildId: undefined });
  assert.deepEqual(parseArgs(["http://x", "--expect-build-id", COMMIT]), { base: "http://x", expectBuildId: COMMIT });
  assert.deepEqual(parseArgs(["--expect-build-id", COMMIT, "http://x"]), { base: "http://x", expectBuildId: COMMIT });
  for (const bad of [[], ["--expect-build-id"], ["http://x", "--expect-build-id", "rehearsal"], ["http://x", "--expect-build-id", COMMIT.toUpperCase()], ["http://x", "--open"], ["http://x", "http://y"]]) {
    assert.ok(parseArgs(bad).error, JSON.stringify(bad));
  }
  const run = spawnSync(process.execPath, [script, "http://127.0.0.1:1", "--expect-build-id", "rehearsal"], { encoding: "utf8" });
  assert.equal(run.status, 2);
  assert.match(run.stderr, /is not a 40-digit commit/);
});

test("/api/alive against the commit expected: the same passes; another, a label, or no answer fails; without an expectation it is only shown", async () => {
  const same = await alive({ build_id: COMMIT });
  const other = await alive({ build_id: OTHER });
  const label = await alive({ build_id: "rehearsal" });
  const none = await alive(null);
  try {
    assert.deepEqual(await checkBuildId(same.call, COMMIT), { ok: true, text: `build_id ${COMMIT} is the one expected` });
    const wrong = await checkBuildId(other.call, COMMIT);
    assert.equal(wrong.ok, false);
    assert.match(wrong.text, new RegExp(`build_id ${OTHER}; ${COMMIT} was expected`));
    assert.equal((await checkBuildId(label.call, COMMIT)).ok, false);
    const silent = await checkBuildId(none.call, COMMIT);
    assert.equal(silent.ok, false);
    assert.match(silent.text, /\(not read\)/);
    // No expectation: shown, never a failure (what check.mjs did before).
    for (const s of [same, other, label, none]) assert.equal((await checkBuildId(s.call, undefined)).ok, true);
    assert.match((await checkBuildId(label.call, undefined)).text, /build_id rehearsal \(not compared: no --expect-build-id\)/);
  } finally {
    await Promise.all([same.close(), other.close(), label.close(), none.close()]);
  }
});
