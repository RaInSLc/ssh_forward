import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ActiveInstance, Host, Tunnel, TunnelType } from "../types";
import { TunnelList } from "./TunnelList";

const kinds: TunnelType[] = ["local", "remote", "dynamic"];
const variants = ["unchanged", "port", "keepalive", "kind", "wildcard"] as const;
const modes = { local: "Local", remote: "Remote", dynamic: "SOCKS5" };
const host: Host = { id: "b", name: "目标", username: "demo", hostname: "2001:db8::12",
  port: 22, auth: { type: "ssh_agent" }, enabled: true, jump_host_id: "a" };
const jump: Host = { ...host, id: "a", hostname: "jump.example", name: "跳板", jump_host_id: undefined };

afterEach(cleanup);

describe.each(kinds)("当前运行的 %s 转发", (kind) => {
  it.each(variants)("卡片及表格使用实际方向、地址和实例号 · %s", (variant) => {
    const changed = variant !== "unchanged";
    const wildcard = kind !== "remote" && variant === "wildcard";
    const moved = variant === "port" || variant === "kind";
    const nextKind = variant === "kind" ? (kind === "local" ? "remote" : "local") : kind;
    const route: Tunnel = {
      id: "id", name: "transit", type: nextKind, host_id: "b",
      local: { host: "::1", port: moved ? 3001 : 3000 },
      remote: nextKind === "dynamic" ? undefined :
        { host: nextKind === "remote" ? "::" : "127.0.0.1", port: moved ? 9001 : 9000 },
      enabled: true, auto_open_browser: false,
    };
    const active: ActiveInstance = {
      name: route.name, tunnelId: route.id, tunnelKind: kind, instanceId: 81,
      localListen: wildcard ? "[::]:3000" : "[::1]:3000", targetHostname: host.hostname, jumpHostname: jump.hostname,
      targetSummary: kind === "remote" ? "[::]:9000" :
        kind === "local" ? "127.0.0.1:9000" : "SOCKS5 动态代理",
      configDrift: changed ? "配置与运行参数不同" : undefined,
      removedFromConfig: false, state: "running",
    };
    const expected = kind === "remote" ? "[2001:db8::12]:9000" :
      kind === "local" ? "[::1]:3000" : "socks5://[::1]:3000";
    const copy = vi.fn();
    const action = vi.fn(async () => "");
    const checkHealth = vi.fn(async () => {});
    const { container } = render(<TunnelList hosts={[host, jump]} tunnels={[route]}
      statuses={{ transit: { state: "running", configDrift: active.configDrift } }}
      activeInstances={[active]} groups={[{ key: "one", name: "group", caption: "", tunnels: [route] }]}
      groupByHost={false} collapsedGroups={[]} viewMode="grid" advancedMode
      selectedIds={[]} pinnedIds={[]} batchBusy={false} copiedId={null}
      toggleGroup={vi.fn()} toggleSelected={vi.fn()} togglePinned={vi.fn()} setSelectedIds={vi.fn()}
      runGroup={vi.fn()} copy={copy} action={action} checkHealth={checkHealth} diagnostics={vi.fn()}
      edit={vi.fn()} editHost={vi.fn()} remove={vi.fn()} duplicate={vi.fn()} />);

    for (const selector of [".tunnel-card", ".tunnels-table tbody tr"]) {
      const root = container.querySelector<HTMLElement>(selector)!;
      const view = within(root);
      const line = root.querySelector(".tunnel-route, .table-route-cell")!.textContent!;
      expect(line).toContain(active.localListen);
      if (wildcard) expect(root.textContent).toContain(`复制地址 · ${expected}`);
      expect(line).not.toContain(":3001");
      expect(line).not.toContain(":9001");
      expect(root.querySelector(".mode-badge")?.textContent).toContain(modes[kind]);
      if (kind === "remote") {
        expect(line).toContain("[::]:9000");
        expect(line.indexOf("[::]:9000")).toBeLessThan(line.indexOf("[::1]:3000"));
        expect(root.textContent).toContain("复制地址 · [2001:db8::12]:9000");
        if (selector === ".tunnel-card") expect(root.textContent).toContain("反向回传");
      }
      if (changed) expect(root.textContent).toContain("下次启动");
      if (moved) expect(root.textContent).toContain(":3001");
      fireEvent.click(view.getByTitle(`复制 ${expected}`));
      expect(copy).toHaveBeenLastCalledWith(expected, expect.any(String));
      expect(Boolean(view.queryByText(/^打开(浏览器)?$/))).toBe(kind === "local");
      fireEvent.click(view.getByText("检查"));
      expect(checkHealth).toHaveBeenLastCalledWith(route, 81);
      fireEvent.click(view.getByText("停止"));
      expect(action).toHaveBeenLastCalledWith("stop_tunnel", {
        id: route.id, name: route.name, instanceId: 81,
      });
    }
  });
});
