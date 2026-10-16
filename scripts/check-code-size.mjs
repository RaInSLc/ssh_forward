#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { extname, join } from "node:path";

const limit = 500;
const extensions = new Set([".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".sh", ".ps1", ".css", ".scss"]);
const roots = new Set(["apps", "crates", "scripts"]);

function collectFiles(directory) {
  const found = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (["node_modules", "target", "dist", "gen", ".git"].includes(entry.name)) continue;
    const path = join(directory, entry.name).replaceAll("\\", "/");
    if (entry.isDirectory()) found.push(...collectFiles(path));
    else if (entry.isFile()) found.push(path);
  }
  return found;
}

let names;
try {
  names = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
    stdio: ["ignore", "pipe", "ignore"],
  }).toString("utf8").split("\0").filter(Boolean);
} catch {
  names = [...roots].flatMap((root) => collectFiles(root));
}
const violations = [];

for (const name of names) {
  const parts = name.split("/");
  if (!roots.has(parts[0]) || !extensions.has(extname(name)) || parts.includes("gen")) continue;
  const bytes = readFileSync(name);
  const lines = bytes.length === 0 ? 0 : bytes.toString("utf8").split(/\n/).length - (bytes.at(-1) === 10 ? 1 : 0);
  if (lines > limit) violations.push(`${name}: ${lines} lines (allowed ${limit})`);
}

if (violations.length) {
  console.error("Code size check failed:");
  for (const violation of violations) console.error(`  ${violation}`);
  process.exit(1);
}
console.log(`Code size check passed: all code files <= ${limit} lines.`);
