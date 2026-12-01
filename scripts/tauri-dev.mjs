#!/usr/bin/env node

import { spawn } from "node:child_process";
import { createServer } from "node:net";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const desktopRoot = join(repositoryRoot, "apps", "desktop");
const viteEntry = join(desktopRoot, "node_modules", "vite", "bin", "vite.js");
const tauriEntry = join(desktopRoot, "node_modules", "@tauri-apps", "cli", "tauri.js");
const host = "127.0.0.1";

function reservePort() {
  return new Promise((resolvePort, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, host, () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        server.close();
        reject(new Error("无法读取随机开发端口"));
        return;
      }
      server.close((error) => error ? reject(error) : resolvePort(address.port));
    });
  });
}

async function waitForVite(url, process) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (process.exitCode !== null) {
      throw new Error(`Vite 提前退出，退出码：${process.exitCode}`);
    }
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(500) });
      if (response.ok) return;
    } catch {
      // Vite may still be starting; retry until the deadline.
    }
    await new Promise((resolveDelay) => setTimeout(resolveDelay, 100));
  }
  throw new Error(`Vite 未能在期限内启动：${url}`);
}

function stop(process) {
  if (process && process.exitCode === null) process.kill();
}

async function main() {
  if (!existsSync(viteEntry)) {
    throw new Error(`未找到 Vite：${viteEntry}，请先在 apps/desktop 执行 npm ci`);
  }
  if (!existsSync(tauriEntry)) {
    throw new Error(`未找到 Tauri CLI：${tauriEntry}，请先在 apps/desktop 执行 npm ci`);
  }

  const port = await reservePort();
  const url = `http://${host}:${port}`;
  const viteOnly = process.argv.includes("--vite-only");
  console.log(`Starting Vite on random development port ${port}`);
  const vite = spawn(process.execPath, [viteEntry, "--host", host, "--port", String(port), "--strictPort"], {
    cwd: desktopRoot,
    stdio: "inherit",
    env: { ...process.env, BROWSER: "none" },
  });

  let tauri;
  let shuttingDown = false;
  const cleanup = () => {
    if (shuttingDown) return;
    shuttingDown = true;
    stop(tauri);
    stop(vite);
  };
  process.once("SIGINT", cleanup);
  process.once("SIGTERM", cleanup);
  vite.once("exit", (code) => {
    if (!shuttingDown && !tauri && !viteOnly) {
      cleanup();
      console.error(`Vite 退出，退出码：${code ?? "unknown"}`);
      process.exitCode = 1;
    }
  });

  try {
    await waitForVite(url, vite);
    if (viteOnly) {
      const exitCode = await new Promise((resolveExit) => {
        vite.once("exit", (code, signal) => resolveExit(code ?? (signal ? 1 : 0)));
      });
      process.exitCode = exitCode;
      return;
    }
    console.log(`Starting Tauri with ${url}`);
    const config = JSON.stringify({
      build: { beforeDevCommand: null, devUrl: url },
    });
    tauri = spawn(process.execPath, [tauriEntry, "dev", "--config", config], {
      cwd: desktopRoot,
      stdio: "inherit",
      env: { ...process.env, TAURI_DEV_PORT: String(port) },
    });
    const exitCode = await new Promise((resolveExit) => {
      tauri.once("exit", (code, signal) => resolveExit(code ?? (signal ? 1 : 0)));
    });
    process.exitCode = exitCode;
  } finally {
    cleanup();
  }
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
});
