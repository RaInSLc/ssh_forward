import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { BATCH_CONCURRENCY, useBatchActions } from "./useBatchActions";
import type { Snapshot, Tunnel } from "../types";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

function makeTunnel(index: number): Tunnel {
  return {
    id: `t-${index}`,
    name: `tunnel-${index}`,
    host_id: "h-1",
    type: "local",
    local: { host: "127.0.0.1", port: 18000 + index },
    remote: { host: "127.0.0.1", port: 8000 + index },
    auto_start: false,
    auto_reconnect: true,
    auto_open_browser: false,
    enabled: true,
  };
}

function makeSnapshot(tunnels: Tunnel[]): Snapshot {
  return {
    path: "config.json",
    version: "0.1.30",
    platform: "windows",
    supportsPasswordAuth: true,
    config: {
      settings: {
        host_key_policy: "accept_new",
        connect_timeout_seconds: 10,
        server_alive_interval_seconds: 15,
        server_alive_count_max: 3,
        tcp_keep_alive: true,
        compression: false,
      },
      hosts: [{
        id: "h-1",
        name: "prod",
        hostname: "example.test",
        port: 22,
        username: "deploy",
        auth: { type: "ssh_agent" },
        enabled: true,
      }],
      tunnels,
    },
    statuses: {},
    supervisor: { state: "running" },
  };
}

describe("useBatchActions 并发批处理", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("按上限并发启动多个隧道并回调记录使用频次", async () => {
    const tunnels = Array.from({ length: 6 }, (_, index) => makeTunnel(index + 1));
    let active = 0;
    let peak = 0;
    const pending: Array<() => void> = [];
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") return Promise.resolve(makeSnapshot(tunnels));
      active += 1;
      peak = Math.max(peak, active);
      return new Promise<void>((resolve) => {
        pending.push(() => {
          active -= 1;
          resolve();
        });
      });
    });

    const loadData = vi.fn().mockResolvedValue(undefined);
    const onTunnelUsed = vi.fn();
    const { result } = renderHook(() => useBatchActions(loadData, { current: false }, onTunnelUsed));

    let runPromise!: Promise<void>;
    await act(async () => {
      runPromise = result.current.run("start_tunnel", tunnels);
      await Promise.resolve();
      await Promise.resolve();
    });

    // 应立即并发启动 BATCH_CONCURRENCY 个，而不是串行等待第一个。
    expect(peak).toBe(BATCH_CONCURRENCY);
    expect(pending).toHaveLength(BATCH_CONCURRENCY);

    // 逐步释放第一批并拉起剩余 2 个。
    await act(async () => {
      while (pending.length) {
        const next = pending.shift();
        next?.();
        await Promise.resolve();
        await Promise.resolve();
      }
      await runPromise;
    });

    expect(peak).toBe(BATCH_CONCURRENCY);
    expect(onTunnelUsed).toHaveBeenCalledWith(tunnels.map((item) => item.id));
    expect(result.current.result).toContain("成功 6，跳过 0，失败 0");
  });
});
