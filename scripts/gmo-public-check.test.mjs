import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { MARKS, PUBLIC_PARTS, problemsOf } from "./gmo-public-check.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function part(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gmo-public-"));
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    fs.writeFileSync(path.join(dir, name), text);
  }
  return dir;
}

const CLEAN = {
  "src/main.rs": '#[cfg(feature = "account")]\n#[path = "../account/mod.rs"]\nmod account;\nfn main() {}\n',
  "Cargo.toml": '[dependencies]\nring = { version = "0.17", optional = true }\n',
  "provider.json": '{"name": "x"}',
};

test("this tree's public part is clean", () => {
  const dir = path.join(root, "examples/provider-gmo-fx");
  assert.deepEqual(problemsOf(dir), []);
});

test("this tree's gmo-coin is clean as a whole", () => {
  const dir = path.join(root, "examples/provider-gmo-coin");
  assert.deepEqual(problemsOf(dir), []);
  assert.ok(PUBLIC_PARTS.includes("provider-gmo-coin"));
});

test("a private path added to gmo-coin's src is found", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gmo-coin-copy-"));
  fs.cpSync(path.join(root, "examples/provider-gmo-coin"), dir, { recursive: true, filter: (s) => !s.includes("/target") });
  fs.appendFileSync(path.join(dir, "src/gmo.rs"), '\nfn p() -> &\'static str { "/private/v1/account/assets" }\n');
  assert.ok(problemsOf(dir).length >= 1);
});

test("a clean part has no problems", () => {
  assert.deepEqual(problemsOf(part(CLEAN)), []);
});

test("every mark is found where it is written (each mark one by one)", () => {
  const samples = [
    "https://x/private/v1/a",
    "API-SIGN",
    "api_key",
    "HMAC",
    "ensure_access()",
    "/v1/order",
  ];
  assert.equal(samples.length, MARKS.length);
  for (const text of samples) {
    const dir = part({ ...CLEAN, "src/gmo.rs": `fn f() { let _ = "${text}"; }\n` });
    assert.equal(problemsOf(dir).length, 1, text);
  }
});

test("the account directory, the target and the test files are not read", () => {
  const dir = part({
    ...CLEAN,
    "account/mod.rs": "/private/v1 API-SIGN hmac",
    "target/x.rs": "/private/v1",
    "src/tests.rs": 'assert!(!url.contains("/private"));',
  });
  assert.deepEqual(problemsOf(dir), []);
});

test("the account module without its feature, a plain ring and a key parameter are found", () => {
  const dir = part({
    ...CLEAN,
    "src/main.rs": '#[path = "../account/mod.rs"]\nmod account;\n',
    "Cargo.toml": 'ring = "0.17"\n',
    "provider.json": '{"params": [{"name": "k"}]}',
  });
  assert.equal(problemsOf(dir).length, 3);
});
