import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { aiLines, checkAiWords, rustStrings } from "./ai-words.mjs";
import { tmpDir } from "./test-tmp.mjs";

/** A throwaway root with one screen file and an agent.rs. */
function fixture(screen, agent) {
  const root = tmpDir("ai-words-");
  fs.mkdirSync(path.join(root, "frontend/src"), { recursive: true });
  fs.mkdirSync(path.join(root, "crates/qrp-cli/src"), { recursive: true });
  fs.writeFileSync(path.join(root, "frontend/src/Screen.tsx"), screen);
  fs.writeFileSync(path.join(root, "crates/qrp-cli/src/agent.rs"), agent);
  return root;
}

test("reads the Rust strings, not the comments", () => {
  assert.deepEqual(rustStrings('// 「コメント」\nconst A: &str = "言う「画面の語」";\nlet c = \'"\'; let r = r#"生「の」"#;'), ["言う「画面の語」", "生「の」"]);
});

test("reads a screen's actions, rules and the conditions for the AI, not its other lines", () => {
  const text = aiLines('const x = "「ほか」";\nconst a = { about: "「流す」を押す" };\nexport function conditionsForAi(c) {\n  return "「現金に追従」";\n}\nconst y = "「後」";');
  assert.match(text, /流す/);
  assert.match(text, /現金に追従/);
  assert.doesNotMatch(text, /ほか|後/);
});

test("passes a word the screen writes, and fails a paraphrase the screen does not (ベータ台帳 #13)", () => {
  const screen = '<label>予算を現金に追従させる</label>\nexport function conditionsForAi(c) {\n  return "「予算を現金に追従させる」";\n}\n';
  assert.deepEqual(checkAiWords(fixture(screen, 'const S: &str = "say 「予算を現金に追従させる」, not 現金に合わせる";')), []);
  const problems = checkAiWords(fixture(screen, 'const S: &str = "say 「現金に合わせる」";'));
  assert.equal(problems.length, 1);
  assert.match(problems[0], /agent\.rs: AI に渡す語「現金に合わせる」/);
});

test("does not let a word quoted to the AI find itself", () => {
  const screen = 'const a = { about: "「どこにもない」を押す" };\n';
  assert.equal(checkAiWords(fixture(screen, "")).length, 1);
});

test("the repository's AI texts use the screen's words", () => {
  assert.deepEqual(checkAiWords(), []);
});
