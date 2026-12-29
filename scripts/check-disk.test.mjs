// The free-disk stop at the start of scripts/check.sh: with a `df` that says the disk is short, the run stops with exit 3 and
// the numbers, before any step (a fake `cargo` that records its calls is on the PATH to see that none was made); with room, it goes on.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

const root = path.resolve(import.meta.dirname, "..");

function run({ freeKb, args = ["rust"], builtTarget = false }) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "check-disk-"));
  const bin = path.join(dir, "bin");
  fs.mkdirSync(bin);
  const calls = path.join(dir, "cargo-calls");
  fs.writeFileSync(path.join(bin, "df"), `#!/bin/sh\nprintf 'Filesystem 1024-blocks Used Available Capacity Mounted on\\n/dev/x 500000000 1 ${freeKb} 1%% /\\n'\n`, { mode: 0o755 });
  fs.writeFileSync(path.join(bin, "cargo"), `#!/bin/sh\necho "$@" >> "${calls}"\nexit 0\n`, { mode: 0o755 });
  const target = path.join(dir, "target");
  if (builtTarget) fs.mkdirSync(path.join(target, "debug"), { recursive: true });
  const result = spawnSync("sh", [path.join(root, "scripts/check.sh"), ...args], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, CARGO_TARGET_DIR: target },
  });
  return { status: result.status, stderr: result.stderr, calls: fs.existsSync(calls) ? fs.readFileSync(calls, "utf8") : "" };
}
const gb = (n) => n * 1048576;

test("a first run with less than 20 GB free stops with exit 3, says how much is free and how much it needs, and runs nothing", () => {
  const r = run({ freeKb: gb(12) });
  assert.equal(r.status, 3);
  assert.match(r.stderr, /the free disk is short: 12 GB free where .* needs 20 GB\. Nothing was run\./);
  assert.equal(r.calls, "");
});

test("a run on a target dir that is built already needs 8 GB: 9 GB goes on, 7 GB stops", () => {
  const stops = run({ freeKb: gb(7), builtTarget: true });
  assert.equal(stops.status, 3);
  assert.match(stops.stderr, /7 GB free .* needs 8 GB/);
  assert.equal(stops.calls, "");
  const goes = run({ freeKb: gb(9), builtTarget: true });
  assert.equal(goes.status, 0);
  assert.match(goes.calls, /fmt --check/);
});

test("with room for a first run, the steps start (the fake cargo is called) and the exit is 0", () => {
  const r = run({ freeKb: gb(30) });
  assert.equal(r.status, 0);
  assert.match(r.calls, /fmt --check/);
  assert.match(r.calls, /clippy/);
});

test("the node checks need 2 GB where the repository lives", () => {
  const r = run({ freeKb: gb(1), args: ["handbook"] });
  assert.equal(r.status, 3);
  assert.match(r.stderr, /1 GB free .* needs 2 GB/);
});
