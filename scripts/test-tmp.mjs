// A temporary folder for a test, removed when the test's process ends.
//
// The tests of the scripts made their folders with `mkdtempSync` and left them: about 8,000
// in the machine's temporary folder after two weeks of `scripts/check.sh` (2026-12-13).
// `node --test` runs each test file in its own process, so the folders of a file go when
// that file is done, whether its tests passed or not.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const made = [];

process.on("exit", () => {
  for (const dir of made) {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

/** Makes `<tmp>/<prefix>XXXXXX` and returns its path. */
export function tmpDir(prefix) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  made.push(dir);
  return dir;
}
