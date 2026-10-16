#!/usr/bin/env node
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const ARCH = {
  x64: /(?:^|[._-])(x64|x86_64)(?:[._-]|$)/i,
  arm64: /(?:^|[._-])(aarch64|arm64)(?:[._-]|$)/i,
};

function candidates(files, suffix, architecture) {
  return files.filter((file) => file.toLowerCase().endsWith(suffix) && ARCH[architecture].test(file));
}

function unique(files, label) {
  if (files.length !== 1) {
    throw new Error(`${label} requires exactly one asset, found ${files.length}: ${files.join(", ") || "none"}`);
  }
  return files[0];
}

function windowsAsset(files) {
  const nsis = candidates(files, ".nsis.zip", "x64");
  if (nsis.length) return unique(nsis, "windows-x86_64 .nsis.zip");
  return unique(candidates(files, "-setup.exe", "x64"), "windows-x86_64 setup.exe");
}

function signedPlatform(assetsDir, files, asset, baseUrl) {
  const signatureName = `${asset}.sig`;
  if (!files.includes(signatureName)) throw new Error(`missing signature for ${asset}`);
  const signature = readFileSync(join(assetsDir, signatureName), "utf8").trim();
  if (!signature) throw new Error(`signature is empty for ${asset}`);
  return { signature, url: `${baseUrl}/${encodeURIComponent(asset)}` };
}

export function generateUpdaterManifest({ assetsDir, tag, repo, output }) {
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) throw new Error(`invalid release tag: ${tag || "<empty>"}`);
  if (!/^[^/\s]+\/[^/\s]+$/.test(repo)) throw new Error(`invalid GitHub repository: ${repo || "<empty>"}`);

  const directory = resolve(assetsDir);
  const files = readdirSync(directory, { withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => entry.name);
  const selected = {
    "windows-x86_64": windowsAsset(files),
    "darwin-x86_64": unique(candidates(files, ".app.tar.gz", "x64"), "darwin-x86_64 .app.tar.gz"),
    "darwin-aarch64": unique(candidates(files, ".app.tar.gz", "arm64"), "darwin-aarch64 .app.tar.gz"),
  };
  const baseUrl = `https://github.com/${repo}/releases/download/${tag}`;
  const platforms = Object.fromEntries(
    Object.entries(selected).map(([platform, asset]) => [
      platform,
      signedPlatform(directory, files, asset, baseUrl),
    ]),
  );
  const manifest = {
    version: tag.slice(1),
    notes: `Release ${tag}`,
    pub_date: new Date().toISOString(),
    platforms,
  };
  const outputPath = resolve(output || join(directory, "latest.json"));
  writeFileSync(outputPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  return { manifest, outputPath };
}

function main() {
  const [assetsArg, tagArg, repoArg, outputArg] = process.argv.slice(2);
  const result = generateUpdaterManifest({
    assetsDir: assetsArg || process.env.ASSETS_DIR || "release-assets",
    tag: tagArg || process.env.RELEASE_TAG || "",
    repo: repoArg || process.env.GITHUB_REPOSITORY || "",
    output: outputArg || process.env.OUTPUT_PATH,
  });
  console.log(`Updater manifest written to ${basename(result.outputPath)} for ${result.manifest.version}.`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    main();
  } catch (error) {
    console.error(`Updater manifest generation failed: ${error.message}`);
    process.exitCode = 1;
  }
}
