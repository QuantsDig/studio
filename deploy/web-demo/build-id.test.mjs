// node --test deploy/web-demo/build-id.test.mjs — what build.sh takes as QDS_BUILD_ID (build-id.sh). No build is run.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const COMMIT = "0123456789abcdef0123456789abcdef01234567";

/** Runs `qds_check_build_id <value>` as build.sh does (a POSIX sh, `set -eu`). */
function check(value) {
  const run = spawnSync("sh", ["-c", `set -eu; . "$1/build-id.sh"; qds_check_build_id "$2"`, "sh", here, value], { encoding: "utf8" });
  return { status: run.status, stderr: run.stderr };
}

test("a 40-digit commit passes without a word", () => {
  assert.deepEqual(check(COMMIT), { status: 0, stderr: "" });
});

test("a label (rehearsal, a tree number, a short commit, upper case, 41 digits) goes on with one line that says it is a build to try", () => {
  for (const label of ["rehearsal", "local", "unknown", "e00c657d", COMMIT.toUpperCase(), `${COMMIT}0`, COMMIT.slice(1), "2026.12.29-try"]) {
    const run = check(label);
    assert.equal(run.status, 0, label);
    assert.match(run.stderr, /is not a 40-digit commit: the dist is a build to try/, label);
    assert.equal(run.stderr.trim().split("\n").length, 1, label);
  }
});

test("a value that cannot be one word stops (a space, a slash, a quote, a line break, 65 characters)", () => {
  for (const bad of ["a b", "a/b", "a'b", 'a"b', "a\nb", "a;b", "$(x)", "x".repeat(65)]) {
    const run = check(bad);
    assert.equal(run.status, 1, JSON.stringify(bad));
    assert.match(run.stderr, /build\.sh: QDS_BUILD_ID/);
  }
  assert.equal(check("x".repeat(64)).status, 0);
});

test("build.sh stops on such a value before it builds anything", () => {
  const run = spawnSync("sh", [path.join(here, "build.sh")], { encoding: "utf8", env: { ...process.env, QDS_BUILD_ID: "a b", PATH: "/usr/bin:/bin" } });
  assert.equal(run.status, 1);
  assert.match(run.stderr, /QDS_BUILD_ID=a b is not a version/);
});
