import { beforeEach, describe, expect, it } from "vitest";
import {
  filterTunnels,
  formatUptime,
  loadPinnedIds,
  loadTunnelUsage,
  recordTunnelUsage,
  saveSortMode,
  sortTunnelGroups,
  sortTunnels,
  storedSortMode,
  togglePinnedId,
} from "./tunnelUsage";
import type { Host, Status, Tunnel, TunnelGroup } from "./types";

function makeTunnel(id: string, name: string, hostId: string, extra: Partial<Tunnel> = {}): Tunnel {
  return {
    id,
    name,
    host_id: hostId,
    type: "local",
    local: { host: "127.0.0.1", port: 18080 },
    remote: { host: "127.0.0.1", port: 80 },
    auto_start: false,
    auto_reconnect: true,
    auto_open_browser: false,
    enabled: true,
    ...extra,
  };
}

describe("tunnelUsage 与常用优先排序", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("默认启用常用优先排序，并持久化切换", () => {
    expect(storedSortMode()).toBe("frequent");
    saveSortMode("config");
    expect(storedSortMode()).toBe("config");
  });

  it("持久化记录使用频次并容错非法 JSON", () => {
    localStorage.setItem("ssh-forward-tunnel-usage", "{broken");
    expect(loadTunnelUsage()).toEqual({});

    let usage = recordTunnelUsage({}, ["a", "b"], 1000);
    usage = recordTunnelUsage(usage, ["b"], 2000);
    expect(loadTunnelUsage()).toEqual({
      a: { count: 1, lastUsedAt: 1000 },
      b: { count: 2, lastUsedAt: 2000 },
    });
  });

  it("按使用频次、最近使用、运行状态和自启排序，config 模式保留原顺序", () => {
    const t1 = makeTunnel("t1", "rare", "h1");
    const t2 = makeTunnel("t2", "running-idle", "h1");
    const t3 = makeTunnel("t3", "frequent-old", "h1");
    const t4 = makeTunnel("t4", "frequent-new", "h1");
    const t5 = makeTunnel("t5", "disabled", "h1", { enabled: false });
    const statuses: Record<string, Status> = { "running-idle": { state: "running" } };
    const usage = {
      t3: { count: 3, lastUsedAt: 1000 },
      t4: { count: 3, lastUsedAt: 5000 },
    };

    const sorted = sortTunnels([t5, t1, t2, t3, t4], statuses, usage, "frequent");
    expect(sorted.map((item) => item.id)).toEqual(["t4", "t3", "t2", "t1", "t5"]);

    const original = sortTunnels([t5, t1, t2, t3, t4], statuses, usage, "config");
    expect(original.map((item) => item.id)).toEqual(["t5", "t1", "t2", "t3", "t4"]);
  });

  it("常用服务器分组置顶，未关联服务器始终垫底", () => {
    const groups: TunnelGroup[] = [
      { key: "h1", name: "250", caption: "", tunnels: [makeTunnel("a", "a", "h1")] },
      { key: "__orphan__", name: "未关联服务器", caption: "", tunnels: [makeTunnel("o", "o", "missing")] },
      { key: "h2", name: "70-rainsc", caption: "", tunnels: [makeTunnel("b1", "b1", "h2"), makeTunnel("b2", "b2", "h2")] },
    ];
    const usage = {
      b2: { count: 5, lastUsedAt: 3000 },
      o: { count: 99, lastUsedAt: 9999 },
    };

    const sorted = sortTunnelGroups(groups, {}, usage, "frequent");
    expect(sorted.map((group) => group.key)).toEqual(["h2", "h1", "__orphan__"]);
    expect(sorted[0].tunnels.map((item) => item.id)).toEqual(["b2", "b1"]);
  });

  it("支持手动置顶、搜索与状态过滤以及运行时长格式化", () => {
    const pinned = togglePinnedId([], "t1");
    expect(loadPinnedIds()).toEqual(["t1"]);
    const t1 = makeTunnel("t1", "rare-pinned", "h1", { local: { host: "127.0.0.1", port: 8010 } });
    const t2 = makeTunnel("t2", "hot", "h1", { local: { host: "127.0.0.1", port: 9090 } });
    const usage = { t2: { count: 20, lastUsedAt: 9999 } };
    expect(sortTunnels([t2, t1], {}, usage, "frequent", pinned).map((t) => t.id)).toEqual(["t1", "t2"]);

    const hosts: Host[] = [{
      id: "h1", name: "70-rainsc", hostname: "10.0.0.70", port: 22, username: "u",
      auth: { type: "ssh_agent" }, enabled: true,
    }];
    const statuses: Record<string, Status> = { hot: { state: "running" } };
    expect(filterTunnels([t1, t2], hosts, statuses, "8010", "all").map((t) => t.id)).toEqual(["t1"]);
    expect(filterTunnels([t1, t2], hosts, statuses, "", "running").map((t) => t.id)).toEqual(["t2"]);
    expect(formatUptime(Date.now() - 125_000)).toBe("已运行 2 分钟");
  });
});

