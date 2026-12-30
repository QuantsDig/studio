// scripts/installer-name.ps1: what the scripts that look for an installer (installer-check.ps1) read from a file name, with the
// name `QuantsDig-Setup-<YYYY.M.D.N>.exe` and with the name of the builds before it. It needs PowerShell (`pwsh`, or the
// program named by PWSH); without it, it says so and passes.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { tmpDir } from "./test-tmp.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const lib = path.join(here, "installer-name.ps1");
const pwsh = [process.env.PWSH, "pwsh"].filter(Boolean).find((p) => spawnSync(p, ["-NoProfile", "-Command", "exit 0"], { encoding: "utf8" }).status === 0);
const skip = pwsh ? false : "no PowerShell (pwsh) here";
if (skip) console.error(`installer-name.test: not run: ${skip}`);

const ps = (command) => spawnSync(pwsh, ["-NoProfile", "-Command", `$ErrorActionPreference = 'Stop'; . '${lib}'; ${command}`], { encoding: "utf8" });
const folder = (names) => {
  const dir = tmpDir("installer-name");
  for (const n of names) fs.writeFileSync(path.join(dir, n), "x");
  return dir;
};

test("the version in a name, in the form Windows lists it (YYYY.M.D+N), for the new name and the old one", { skip }, () => {
  const cases = [
    ["QuantsDig-Setup-2026.12.24.3.exe", "2026.12.24+3"],
    ["QuantsDig-Setup-2026.12.24.3-noai.exe", "2026.12.24+3"],
    ["QuantsDig-Setup-2026.12.29.exe", "2026.12.29"],
    ["QuantsDig-Setup-2026.12.29-noai.exe", "2026.12.29"],
    ["QuantsDigStudio_2026.12.24+3_x64-setup.exe", "2026.12.24+3"],
    ["QuantsDigStudio_2026.12.24+3_x64-noai-setup.exe", "2026.12.24+3"],
    ["QuantsDigStudio_2026.12.29_x64-setup.exe", "2026.12.29"],
    ["Quants.Dig.Studio_2026.12.13+2_x64-setup.exe", "2026.12.13+2"],
    // Not installers: the signature, the checksums, another program, a name that only looks like it.
    ["QuantsDig-Setup-2026.12.24.3.exe.sig", ""],
    ["SHA256SUMS.txt", ""],
    ["uninstall.exe", ""],
    ["QuantsDig-Setup-2026.12.exe", ""],
    ["QuantsDig-Setup-2026.12.24.3.5.exe", ""],
  ];
  const r = ps(cases.map(([n]) => `Write-Output ('{0}|' -f (Get-InstallerVersion '${n}'))`).join("; "));
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(r.stdout.trim().split(/\r?\n/), cases.map(([n, v]) => `${v}|`));
});

test("one installer under a folder is found by either name, beside its signature and checksums; none or two stop, and none is chosen", { skip }, () => {
  const find = (dir) => ps(`(Find-Installer '${dir}').Name`);
  const withNew = folder(["QuantsDig-Setup-2026.12.24.3.exe", "QuantsDig-Setup-2026.12.24.3.exe.sig", "SHA256SUMS.txt"]);
  assert.equal(find(withNew).stdout.trim(), "QuantsDig-Setup-2026.12.24.3.exe");
  const withOld = folder(["QuantsDigStudio_2026.12.13+2_x64-setup.exe", "SHA256SUMS.txt"]);
  assert.equal(find(withOld).stdout.trim(), "QuantsDigStudio_2026.12.13+2_x64-setup.exe");
  const none = find(folder(["SHA256SUMS.txt", "other.exe"]));
  assert.notEqual(none.status, 0);
  assert.match(none.stderr, /expected one installer under .*, found 0/);
  const two = find(folder(["QuantsDig-Setup-2026.12.24.3.exe", "QuantsDigStudio_2026.12.13+2_x64-setup.exe"]));
  assert.notEqual(two.status, 0);
  assert.match(two.stderr, /found 2/);
  // One in a sub-folder (a download keeps the artifact's layout) is found too.
  const nested = folder([]);
  fs.mkdirSync(path.join(nested, "sub"));
  fs.writeFileSync(path.join(nested, "sub", "QuantsDig-Setup-2026.12.24.3.exe"), "x");
  assert.equal(find(nested).stdout.trim(), "QuantsDig-Setup-2026.12.24.3.exe");
});
