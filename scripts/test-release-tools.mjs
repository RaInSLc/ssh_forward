#!/usr/bin/env node
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

const scriptsDir = resolve(fileURLToPath(new URL(".", import.meta.url)));
const tagScript = join(scriptsDir, "check-release-tag.mjs");
const manifestScript = join(scriptsDir, "generate-updater-manifest.mjs");

function write(path, value) {
  writeFileSync(path, value, "utf8");
}

function versionFixture(version = "1.2.3") {
  const root = mkdtempSync(join(tmpdir(), "ssh-forward-version-"));
  mkdirSync(join(root, "apps/desktop/src-tauri"), { recursive: true });
  write(join(root, "Cargo.toml"), `[workspace.package]\nversion = "${version}"\n`);
  write(join(root, "apps/desktop/src-tauri/tauri.conf.json"), JSON.stringify({ version }));
  write(join(root, "apps/desktop/package.json"), JSON.stringify({ version }));
  write(join(root, "CHANGELOG.md"), `# Changelog\n\n## [${version}] - 2026-09-28\n`);
  return root;
}

function assetFixture() {
  const root = mkdtempSync(join(tmpdir(), "ssh-forward-assets-"));
  const assets = [
    "ssh-forward_1.2.3_x64.nsis.zip",
    "ssh-forward_1.2.3_x64-setup.exe",
    "ssh-forward_1.2.3_x64.app.tar.gz",
    "ssh-forward_1.2.3_aarch64.app.tar.gz",
  ];
  for (const asset of assets) {
    write(join(root, asset), "asset");
    write(join(root, `${asset}.sig`), `signature-${asset}`);
  }
  write(join(root, "ssh-forward_1.2.3_x64-portable.zip"), "portable");
  write(join(root, "ssh-forward_1.2.3_x64.dmg"), "dmg");
  return root;
}

function expectFailure(script, args, options = {}) {
  const result = spawnSync(process.execPath, [script, ...args], { encoding: "utf8", ...options });
  assert.notEqual(result.status, 0, `expected failure, stdout: ${result.stdout}`);
  return `${result.stdout}${result.stderr}`;
}

{
  const root = versionFixture();
  execFileSync(process.execPath, [tagScript, "v1.2.3"], { cwd: root, stdio: "pipe" });
  assert.match(expectFailure(tagScript, ["1.2.3"], { cwd: root }), /must match/);
  assert.match(expectFailure(tagScript, ["v1.2.4"], { cwd: root }), /does not match/);
}

{
  const assets = assetFixture();
  const output = join(assets, "latest.json");
  execFileSync(process.execPath, [manifestScript, assets, "v1.2.3", "owner/repo", output]);
  const manifest = JSON.parse(readFileSync(output, "utf8"));
  assert.equal(manifest.version, "1.2.3");
  assert.match(manifest.platforms["windows-x86_64"].url, /\.nsis\.zip$/);
  assert.match(manifest.platforms["darwin-x86_64"].url, /x64\.app\.tar\.gz$/);
  assert.match(manifest.platforms["darwin-aarch64"].url, /aarch64\.app\.tar\.gz$/);
  assert.doesNotMatch(JSON.stringify(manifest), /portable|\.dmg|setup\.exe/);
}

{
  const assets = assetFixture();
  rmSync(join(assets, "ssh-forward_1.2.3_x64.nsis.zip"));
  rmSync(join(assets, "ssh-forward_1.2.3_x64.nsis.zip.sig"));
  const output = join(assets, "latest.json");
  execFileSync(process.execPath, [manifestScript, assets, "v1.2.3", "owner/repo", output]);
  const manifest = JSON.parse(readFileSync(output, "utf8"));
  assert.match(manifest.platforms["windows-x86_64"].url, /-setup\.exe$/);
}

{
  const assets = assetFixture();
  write(join(assets, "duplicate_1.2.3_x86_64.nsis.zip"), "asset");
  write(join(assets, "duplicate_1.2.3_x86_64.nsis.zip.sig"), "signature");
  assert.match(expectFailure(manifestScript, [assets, "v1.2.3", "owner/repo"]), /exactly one/);
}

{
  const assets = assetFixture();
  rmSync(join(assets, "ssh-forward_1.2.3_aarch64.app.tar.gz.sig"));
  assert.match(expectFailure(manifestScript, [assets, "v1.2.3", "owner/repo"]), /missing signature/);
}

{
  const assets = assetFixture();
  const signature = join(assets, "ssh-forward_1.2.3_x64.app.tar.gz.sig");
  write(signature, "");
  assert.match(expectFailure(manifestScript, [assets, "v1.2.3", "owner/repo"]), /signature is empty/);
}

{
  const assets = assetFixture();
  rmSync(join(assets, "ssh-forward_1.2.3_aarch64.app.tar.gz"));
  rmSync(join(assets, "ssh-forward_1.2.3_aarch64.app.tar.gz.sig"));
  assert.match(expectFailure(manifestScript, [assets, "v1.2.3", "owner/repo"]), /found 0/);
}

console.log("Release tool tests passed.");
