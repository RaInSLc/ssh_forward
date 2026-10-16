#!/usr/bin/env node
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

function cargoVersion(root) {
  const text = readFileSync(join(root, "Cargo.toml"), "utf8");
  const section = text.match(/\[workspace\.package\]([\s\S]*?)(?=\n\[|$)/);
  const version = section?.[1].match(/^version\s*=\s*"([^"]+)"/m)?.[1];
  if (!version) throw new Error("Cargo.toml [workspace.package] version not found");
  return version;
}

function jsonVersion(root, relativePath) {
  const value = JSON.parse(readFileSync(join(root, relativePath), "utf8")).version;
  if (typeof value !== "string") throw new Error(`${relativePath} version not found`);
  return value;
}

export function checkReleaseTag(root, tag) {
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) {
    throw new Error(`release tag must match vX.Y.Z exactly: ${tag || "<empty>"}`);
  }

  const expected = tag.slice(1);
  const versions = [
    ["Cargo.toml", cargoVersion(root)],
    ["apps/desktop/src-tauri/tauri.conf.json", jsonVersion(root, "apps/desktop/src-tauri/tauri.conf.json")],
    ["apps/desktop/package.json", jsonVersion(root, "apps/desktop/package.json")],
  ];
  const mismatches = versions.filter(([, version]) => version !== expected);
  if (mismatches.length) {
    throw new Error(
      `release tag ${tag} does not match internal version ${expected}: ` +
        mismatches.map(([source, version]) => `${source}=${version}`).join(", "),
    );
  }

  const changelog = readFileSync(join(root, "CHANGELOG.md"), "utf8");
  const headings = [...changelog.matchAll(/^##\s+\[([^\]]+)\]/gm)].map((match) => match[1]);
  if (!headings.includes(expected)) {
    throw new Error(`CHANGELOG.md has no [${expected}] release heading`);
  }
  return expected;
}

function main() {
  const tag = process.argv[2] || process.env.RELEASE_TAG || "";
  const version = checkReleaseTag(resolve(process.cwd()), tag);
  console.log(`Release tag check passed: ${tag} matches version ${version}.`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main();
  } catch (error) {
    console.error(`Release tag check failed: ${error.message}`);
    process.exitCode = 1;
  }
}
