#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const tag = process.argv[2];
if (!tag) throw new Error("用法：node scripts/preflight-release.mjs vX.Y.Z");

const npm = process.platform === "win32" ? "npm.cmd" : "npm";
const node = process.execPath;
const preflightTarget = resolve(root, "target", "preflight-release");
const steps = [
  ["版本一致性", node, ["scripts/check-version.mjs"]],
  ["Release Tag", node, ["scripts/check-release-tag.mjs", tag]],
  ["Schema", node, ["scripts/check-schema.mjs"]],
  ["IPC", node, ["scripts/check-ipc-contract.mjs"]],
  ["代码规模", node, ["scripts/check-code-size.mjs"]],
  ["Rust 格式", "cargo", ["fmt", "--all", "--", "--check"]],
  ["Rust 测试", "cargo", ["test", "--workspace"]],
  ["Rust Clippy", "cargo", ["clippy", "--workspace", "--", "-D", "warnings"]],
  ["前端类型检查", npm, ["--prefix", "apps/desktop", "run", "check"]],
  ["前端测试", npm, ["--prefix", "apps/desktop", "test"]],
  ["前端构建", npm, ["--prefix", "apps/desktop", "run", "build"]],
  ["本地 Tauri 未签名构建", npm, ["--prefix", "apps/desktop", "run", "build:app"]],
];

for (const [name, command, args] of steps) {
  console.log(`\n=== ${name} ===`);
  execFileSync(command, args, {
    cwd: root,
    stdio: "inherit",
    shell: process.platform === "win32" && command === npm,
    env: { ...process.env, CI: "true", CARGO_TARGET_DIR: preflightTarget },
  });
}

console.log(`\n本地发布前检查通过：${tag}`);
