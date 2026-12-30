import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import type { ForwardSample, OverviewSample, SocketSample } from "./connectionMetrics";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn().mockResolvedValue(null) }));

const config = {
  path: "test/site.json", configGeneration: 4, configEpoch: 2, stopEpoch: 3,
  supervisor: { state: "running" }, statuses: {}, activeInstances: [],
  config: {
    settings: { host_key_policy: "strict", connect_timeout_seconds: 10, server_alive_interval_seconds: 15,
      server_alive_count_max: 3, tcp_keep_alive: true, compression: false },
    hosts: [{ id: "host", name: "测试服务器", hostname: "service.test", username: "demo", port: 22,
      auth: { type: "private_key" }, enabled: true }],
    tunnels: [],
  },
};
const socket: SocketSample = {
  role: "service", pid: 40, family: "IPv6", state: "ESTABLISHED", created: "42",
  local: "[::1]:48654", peer: "[::1]:8000", rx: null, tx: null, rttMs: 4, retransmits: 2,
  dataNote: "系统未启用该连接的扩展统计", pathNote: null,
};
const reverse: ForwardSample = {
  id: "orphan", name: "反向测试", kind: "remote", instanceId: 12, pid: 40, policy: "strict",
  status: { state: "running", configDrift: "配置已移除" }, source: "手动启动", removed: true,
  listen: "0.0.0.0:8040", target: "[::1]:8000", planned: null, gateway: true,
  jump: { endpoint: "bastion.test:22", auth: "password" },
  destination: { endpoint: "service.test:22", auth: "private_key" },
  serviceCount: 1, otherCount: 0, truncated: 0, note: null,
  connections: [socket, { ...socket, role: "transport", pid: 41, peer: "192.0.2.1:22" }],
  transport: { sent: "1024", received: "4096" },
};
const stopped: ForwardSample = {
  ...reverse, id: "local", name: "本机测试", kind: "local", instanceId: null, pid: null,
  status: { state: "stopped" }, jump: null, removed: false, listen: "127.0.0.1:8545",
  serviceCount: null, source: null, connections: [], transport: null,
};

function frame(at: number, item = reverse): OverviewSample {
  return { session: "session", configEpoch: 2, configGeneration: 4,
    observedAt: 100000 + at, monotonicMs: at, warnings: [], tcpSupported: true, items: [item, stopped] };
}

const calls = (command: string) => invoke.mock.calls.filter(([name]) => name === command);
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const click = (name: string) => fireEvent.click(button(name));
const show = async (sample: () => unknown = () => frame(100)) => {
  invoke.mockImplementation(async (command: string) => {
    if (command === "get_snapshot") return config;
    if (command === "get_connection_overview") return sample();
    if (command === "get_app_preferences") return { closeToTray: true, autoLaunch: false };
    return null;
  });
  render(<App />);
  await screen.findByText("测试服务器");
  expect(calls("get_connection_overview")).toHaveLength(0);
  click("连接总览");
  await screen.findByRole("button", { name: "查看连接详情 反向测试" });
};

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
  invoke.mockReset();
});

describe("连接总览和实例身份", () => {
  it("默认聚焦运行中，筛选同步汇总，暂停允许手动刷新", async () => {
    let at = 100;
    await show(() => frame(at += 1500));
    expect(screen.queryByText("本机测试")).toBeNull();
    expect(screen.getByText("转发 · 1")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /^全部/ }));
    expect(screen.getByText("转发 · 2")).toBeTruthy();
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "8545" } });
    expect(screen.queryByText("反向测试")).toBeNull();
    expect(screen.getByText("本机测试")).toBeTruthy();
    expect(screen.queryByText("运行隧道")).toBeNull();
    expect(screen.queryByText("近 60 秒")).toBeNull();
    click("重置");
    fireEvent.click(screen.getByRole("button", { name: /需关注/ }));
    expect(screen.queryByText("本机测试")).toBeNull();
    click("暂停采样");
    const before = calls("get_connection_overview").length;
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
    expect(calls("get_connection_overview")).toHaveLength(before);
    await act(async () => { click("刷新"); });
    expect(calls("get_connection_overview")).toHaveLength(before + 1);
    click("转发控制台");
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
    expect(calls("get_connection_overview")).toHaveLength(before + 1);
  });

  it("反向链路逐跳展示，业务速率缺测不填零，TCP 角色可以筛选", async () => {
    await show();
    click("查看连接详情 反向测试");
    expect(screen.getByText("配置认证 · 密码")).toBeTruthy();
    expect(screen.getByText("配置认证 · 私钥")).toBeTruthy();
    expect(screen.getByText(/本机出站连接数/)).toBeTruthy();
    expect(button("复制入口").title).toBe("复制 service.test:8040");
    expect(screen.getByText("复制地址 · service.test:8040")).toBeTruthy();
    expect(screen.getByText("累计 4.0 KiB")).toBeTruthy();
    click("业务 TCP");
    expect(screen.getByText(/系统未启用该连接/)).toBeTruthy();
    expect(screen.queryByText("0 B/s")).toBeNull();
    expect(screen.getByText("TCP 明细 · 2")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("TCP 连接角色"), { target: { value: "service" } });
    expect(screen.getByText("TCP 明细 · 1")).toBeTruthy();
    expect(screen.getByText("2 段")).toBeTruthy();
    expect(screen.getByText("4 ms")).toBeTruthy();
    expect(calls("check_tunnel_health")).toHaveLength(0);
  });

  it("信任来源按节点区分，筛选可以命中跳板子进程，TCP 明细独立查找", async () => {
    const keys = { jump: { added: true, fingerprint: "SHA256:fixture", algorithm: "ssh-ed25519" }, target: null };
    await show(() => frame(200, { ...reverse, records: keys }));
    expect(screen.getByText("累计 1.0 KiB")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("搜索转发连接"), { target: { value: "41" } });
    click("查看连接详情 反向测试");
    fireEvent.click(screen.getByText("主机指纹 · 已匹配 1 / 2 个节点"));
    expect(screen.getByText("本次登记 · ssh-ed25519")).toBeTruthy();
    expect(screen.getByText("SHA256:fixture")).toBeTruthy();
    expect(screen.getByText("没有唯一匹配的明文主机记录")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("搜索 TCP 连接"), { target: { value: "192.0.2.1" } });
    expect(screen.getByText("TCP 明细 · 1")).toBeTruthy();
    expect(screen.getByRole("table").textContent).toContain("SSH 传输");
    expect(screen.getByRole("table").textContent).not.toContain("业务");
  });

  it("关闭校验时不展示可能被误解为已验证的密钥记录", async () => {
    await show(() => frame(100, { ...reverse, policy: "insecure" }));
    click("查看连接详情 反向测试");
    expect(screen.getByText(/此实例未验证主机身份/)).toBeTruthy();
    expect(screen.queryByText(/主机指纹 · 已匹配/)).toBeNull();
  });

  it("移除的实例可以按原编号停止，切换实例后旧页面不能操作新连接", async () => {
    let current = frame(10);
    await show(() => current);
    click("查看连接详情 反向测试");
    expect(button("检查链路").disabled).toBe(true);
    current = frame(1600, { ...reverse, instanceId: 21, note: "正在巡检" });
    await act(async () => { click("停止实例"); });
    expect(calls("stop_tunnel")[0][1]).toEqual({
      id: reverse.id, name: reverse.name, expectedStopEpoch: 3, instanceId: 12,
    });
    expect(await screen.findByText("原实例已结束或发生切换")).toBeTruthy();
    expect(screen.queryByText("停止实例")).toBeNull();
    click("查看最新状态");
    expect(screen.getByText("实例 #21")).toBeTruthy();
    expect(button("停止实例").disabled).toBe(false);
    expect(button("复制入口").disabled).toBe(true);
  });

  it("慢响应被暂停动作作废，跨配置样本不覆盖已有实例", async () => {
    let resolve!: (value: OverviewSample) => void;
    let response: Promise<OverviewSample> | OverviewSample = frame(1500);
    await show(() => response);
    response = new Promise<OverviewSample>((done) => { resolve = done; });
    click("刷新");
    click("暂停采样");
    await act(async () => { resolve(frame(3000, { ...reverse, name: "过期" })); });
    expect(screen.queryByText("过期")).toBeNull();
    response = { ...frame(4500, { ...reverse, name: "其他配置" }), configEpoch: 7 };
    click("刷新");
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("配置已切换"));
    expect(screen.queryByText("其他配置")).toBeNull();
    expect(screen.getByText("反向测试")).toBeTruthy();
  });
});

describe("直连和筛选显示", () => {
  const direct: ForwardSample = {
    ...reverse, id: "ip", jump: null, removed: false, status: { state: "running" },
    kind: "local", listen: "127.0.0.1:4000", target: "localhost:5000", transport: null, connections: [socket],
  };

  it("复现 20 个配置中运行 11 条、7 个 TCP，无系统字节时保留有效趋势及空闲数", async () => {
    const active = Array.from({ length: 11 }, (_, i) => ({
      ...direct, id: String(i), name: i ? `已运行-${i}` : reverse.name,
      serviceCount: i < 7 ? 1 : 0, connections: i < 7 ? [socket] : [],
    }));
    const inactive = Array.from({ length: 9 }, (_, i) => ({ ...stopped, id: `s-${i}`, name: `已停-${i}` }));
    await show(() => ({ ...frame(200), items: [...active, ...inactive] }));
    expect(screen.getByText("转发 · 11")).toBeTruthy();
    expect(screen.queryByText("已停-0")).toBeNull();
    const summary = () => Array.from(document.querySelectorAll(".ov-summary strong"), (el) => el.textContent);
    expect(summary()).toEqual(["11", "7", "4", "0"]);
    expect(button("收发速率").disabled).toBe(true);
    expect(button("TCP 数").getAttribute("aria-pressed")).toBe("true");
    expect(screen.getAllByText(/未启用该连接/)).toHaveLength(1);
    expect(document.querySelector(".ov-empty-plot")).toBeNull();
    expect(document.querySelector(".ov-rates")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /有连接/ }));
    expect(screen.getByText("转发 · 7")).toBeTruthy();
    expect(summary().slice(0, 2)).toEqual(["7", "7"]);
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "已运行-4" } });
    expect(summary().slice(0, 2)).toEqual(["1", "1"]);
    click("重置");
    expect(screen.getByText("转发 · 11")).toBeTruthy();
  });

  it("仅有部分 SSH 可计量时明确标识，原生连接可查看保留路由的原因", async () => {
    let t = 100;
    const native = { ...direct, transportNote: "域名或别名由 OpenSSH 解析" };
    const measured = { ...reverse, name: "已计量", removed: false, status: direct.status };
    await show(() => ({ ...frame(t += 1000), items: [native, measured] }));
    await act(async () => { click("刷新"); });
    expect(screen.getByText("↑ 部分 SSH 发送")).toBeTruthy();
    expect(screen.getByText(/可测速 1 \/ 2 条隧道/)).toBeTruthy();
    expect(screen.getByText("已测累计 1.0 KiB")).toBeTruthy();
    click("查看连接详情 反向测试");
    expect(screen.getByText(/SSH 传输未计量 · 域名或别名由 OpenSSH 解析/)).toBeTruthy();
    expect(screen.getByText("TCP 明细 · 1")).toBeTruthy();
  });

  it("业务连接关闭后优先回到 TCP 数，保留可回看的历史速率", async () => {
    let t = 0;
    let open = true;
    await show(() => frame(t += 1000, { ...direct, serviceCount: open ? 1 : 0,
      connections: open ? [{ ...socket, dataNote: null, rx: String(t), tx: String(2 * t) }] : [] }));
    await act(async () => { click("刷新"); });
    expect(button("收发速率").getAttribute("aria-pressed")).toBe("true");
    open = false;
    await act(async () => { click("刷新"); });
    expect(button("TCP 数").getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByText("暂无已建立的业务连接")).toBeTruthy();
    click("收发速率");
    expect(button("收发速率").getAttribute("aria-pressed")).toBe("true");
  });

  it("停止后给出无运行实例提示，已停止详情不展示流量卡片", async () => {
    let current = frame(100, direct);
    await show(() => current);
    current = { ...frame(200), items: [stopped] };
    await act(async () => { click("刷新"); });
    expect(screen.getByText("当前没有运行中的转发")).toBeTruthy();
    expect(screen.queryByText("近 60 秒")).toBeNull();
    click("查看全部配置");
    click("查看连接详情 本机测试");
    expect(screen.queryByText("近 60 秒")).toBeNull();
    expect(screen.queryByText(/TCP 明细/)).toBeNull();
  });

  it("直连使用独立传输计量，路径延迟的微秒和重传字节不混成毫秒或段数", async () => {
    let t = 0;
    await show(() => frame(t += 1000, { ...direct, transport: { sent: String(t), received: String(t * 2) },
      connections: [socket, { ...socket, role: "transport", pid: 140, byteSource: "ssh",
        rttUs: 92, retransmittedBytes: 4096, retransmits: null, rttMs: null,
        dataNote: null, tx: String(t), rx: String(t * 2) }] }));
    await act(async () => { click("刷新"); });
    expect(screen.getByText("SSH 速率")).toBeTruthy();
    expect(screen.getAllByText("1000 B/s").length).toBeGreaterThan(0);
    click("查看连接详情 反向测试");
    expect(screen.getByText("直连 SSH")).toBeTruthy();
    expect(screen.getByText("92 µs")).toBeTruthy();
    expect(screen.getByRole("table").textContent).toContain("4.0 KiB");
    expect(screen.getByText("本机 ⇄ SSH 目标机")).toBeTruthy();
  });
});

describe("配置切换与用户确认", () => {
  const openSettings = async () => {
    invoke.mockImplementation(async (command: string, args: { path?: string }) => {
      if (command === "get_snapshot") return config;
      if (command === "get_app_preferences") return { closeToTray: true, autoLaunch: false };
      if (command === "get_startup_authorization") return { eligible: 2, approved: ["审核通过的转发"], stored: 1 };
      if (command === "preview_config_switch") return {
        sameFile: false, sharedTrust: true, knownHostsPath: "sites/known_hosts", hostKeyPolicy: "strict",
        routes: ["跳板 A → 目标 B"], approval: "fixture-proof",
      };
      if (command === "set_config_path") return { ...config, path: args.path, configGeneration: 5, configEpoch: 3 };
      return null;
    });
    render(<App />);
    await screen.findByText("测试服务器");
    await act(async () => { click("全局网络与保活设置"); });
  };

  it("默认只加载，保存超时只提交这个字段和对应的切换后基线", async () => {
    await openSettings();
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "sites/new.json" } });
    await act(async () => { click("切换配置"); });
    expect(calls("set_config_path")[0][1]).toEqual({ path: "sites/new.json" });
    expect(calls("preview_config_switch")).toHaveLength(0);
    fireEvent.change(screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)"), { target: { value: "44" } });
    await act(async () => { click("保存全局设置"); });
    expect(calls("save_settings")[0][1]).toEqual({
      expectedPath: "sites/new.json", expectedGeneration: 5, input: { connectTimeoutSeconds: 44 },
    });
  });

  it("当前配置可独立撤销授权，不能向新输入路径发出撤销请求", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    await openSettings();
    expect(await screen.findByText("当前配置 · 下次启动已授权 1 / 2 条")).toBeTruthy();
    expect(calls("get_startup_authorization")[0][1]).toEqual({ epoch: 2, generation: 4 });
    const path = screen.getByLabelText("配置文件路径");
    fireEvent.change(path, { target: { value: "other.json" } });
    expect(button("撤销自启授权").disabled).toBe(true);
    fireEvent.change(path, { target: { value: config.path } });
    fireEvent.click(screen.getByRole("checkbox", { name: /预览并授权/ }));
    await act(async () => { click("撤销自启授权"); });
    expect(calls("revoke_startup_authorization")).toHaveLength(0);
    expect(confirm.mock.calls[0][0]).toContain("保留已建立的转发");
    await act(async () => { click("撤销自启授权"); });
    expect(calls("revoke_startup_authorization")[0][1]).toEqual({ epoch: 2, generation: 4 });
    expect(screen.getByText("当前配置 · 下次启动已授权 0 / 2 条")).toBeTruthy();
    expect((screen.getByRole("checkbox", { name: /预览并授权/ }) as HTMLInputElement).checked).toBe(false);
    expect(calls("save_settings")).toHaveLength(0);
    expect(calls("set_config_path")).toHaveLength(0);
  });

  it("取消授权不切换，重新预览后才提交确认凭据，并重置复选框", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    await openSettings();
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "sites/new.json" } });
    const option = screen.getByRole("checkbox", { name: /预览并授权/ }) as HTMLInputElement;
    expect(option.checked).toBe(false);
    fireEvent.click(option);
    await act(async () => { click("切换配置"); });
    expect(calls("set_config_path")).toHaveLength(0);
    expect(confirm.mock.calls[0][0]).toContain("跳板 A → 目标 B");
    expect(confirm.mock.calls[0][0]).toContain("共用信任记录");
    expect(confirm.mock.calls[0][0]).toContain("仅接受已知主机");
    await act(async () => { click("切换配置"); });
    expect(calls("preview_config_switch")).toHaveLength(2);
    expect(calls("set_config_path")[0][1]).toEqual({ path: "sites/new.json", approval: "fixture-proof" });
    expect(option.checked).toBe(false);
  });
});

describe("连接详情复制通配监听入口", () => {
  it.each([
    ["local", "0.0.0.0:8040", "127.0.0.1:8040"],
    ["dynamic", "[::]:8040", "socks5://[::1]:8040"],
  ] as const)("%s 只复制本机可用入口", async (kind, listen, expected) => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    try {
      await show(() => frame(100, { ...reverse, kind, listen }));
      click("查看连接详情 反向测试");
      expect(screen.getByText(listen)).toBeTruthy();
      expect(button("复制入口").title).toBe(`复制 ${expected}`);
      click("复制入口");
      await screen.findByText("已复制入口地址");
      expect(writeText).toHaveBeenCalledWith(expected);
    } finally {
      if (original) Object.defineProperty(navigator, "clipboard", original);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });
});
