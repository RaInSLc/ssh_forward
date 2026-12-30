import { beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "./App";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));

const base = { id: "a", name: "A", hostname: "a.example.test", port: 22,
  username: "user", auth: { type: "ssh_agent" }, enabled: true };
const target = { ...base, id: "b", name: "B", hostname: "b.example.test", jump_host_id: "a" };
const snapshot = (hosts: (typeof base)[] = [base, target], configGeneration: number | null = 7) => ({
  path: "fixture/config.json", configGeneration: configGeneration ?? undefined,
  version: "0.1.57", platform: "win32", supportsPasswordAuth: true,
  supervisor: { state: "running" }, config: { settings: { host_key_policy: "strict",
    connect_timeout_seconds: 10, server_alive_interval_seconds: 15, server_alive_count_max: 3,
    tcp_keep_alive: true, compression: false }, hosts, tunnels: [] }, statuses: {},
});
const button = async (name: string) => {
  const group = await screen.findByRole("group", { name: `${name} 的连接方式` });
  return within(group).getByRole("button", { name: "SFTP", description: name });
};

beforeEach(() => {
  cleanup();
  localStorage.clear();
  invoke.mockReset();
});

const directory = { path: "/", roots: [], parent: null, entries: [] };
const targetArgs = { id: "b", expectedPath: "fixture/config.json", expectedGeneration: 7 };

function mockApp(connect = vi.fn().mockResolvedValue(directory)) {
  let count = 0;
  invoke.mockImplementation(async (command) => {
    if (command === "get_snapshot") return snapshot();
    if (command === "sftp_begin") return "session-" + (++count);
    if (command === "sftp_connect") return connect();
    if (command === "sftp_list") return directory;
    if (command === "sftp_status") return { connected: true, progress: null };
    if (command === "open_host_ssh") return "已请求打开 SSH 命令行";
    if (command === "open_host_sftp") return "已请求打开 SFTP 命令行";
  });
}

describe("服务器列表 SFTP", () => {
  it("默认进入双栏，两个命令行都只提交目标 B 的 ID 和当前配置身份", async () => {
    mockApp();
    render(<App />);
    const action = await button("B");
    expect(action.title).toContain("经 A");
    fireEvent.click(action);
    await screen.findByText("已连接");
    expect(screen.getByRole("region", { name: "本地文件" })).toBeTruthy();
    expect(screen.getByRole("region", { name: "远程文件" })).toBeTruthy();
    expect(screen.getByText(/user@b.example.test:22 · 经 A/)).toBeTruthy();
    expect(invoke).toHaveBeenCalledWith("sftp_begin", targetArgs);
    expect(invoke).toHaveBeenCalledWith("sftp_connect", { sessionId: "session-1" });
    expect(invoke.mock.calls.some(([name]) => ["start_tunnel", "open_host_terminal", "open_host_ssh", "open_host_sftp"]
      .includes(name))).toBe(false);
    const consoles = within(screen.getByRole("group", { name: "独立命令行" }));
    fireEvent.click(consoles.getByRole("button", { name: "SSH 命令行" }));
    await screen.findByText("已请求打开 SSH 命令行");
    expect(invoke).toHaveBeenCalledWith("open_host_ssh", targetArgs);
    expect(invoke.mock.calls.some(([cmd]) => cmd === "open_host_sftp")).toBe(false);
    fireEvent.click(consoles.getByRole("button", { name: "SFTP 命令行" }));
    await screen.findByText("已请求打开 SFTP 命令行");
    expect(invoke.mock.calls.filter(([cmd]) => cmd.startsWith("open_host_"))).toEqual([
      ["open_host_ssh", targetArgs], ["open_host_sftp", targetArgs],
    ]);
    expect(invoke.mock.calls.some(([cmd]) => ["sftp_close", "start_tunnel"].includes(cmd))).toBe(false);
    expect(screen.getByText("已连接")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "返回" }));
    await button("B");
    expect(invoke).toHaveBeenCalledWith("sftp_close", { sessionId: "session-1" });
  });

  it.each([
    ["禁用主机", snapshot([base, { ...target, enabled: false }])],
    ["禁用跳板", snapshot([{ ...base, enabled: false }, target])],
    ["跳板缺失", snapshot([target])],
    ["配置代次缺失", snapshot([base, target], null)],
  ] as const)("%s 时不允许打开", async (_, data) => {
    invoke.mockResolvedValue(data);
    render(<App />);
    const action = await button("B");
    expect(action.hasAttribute("disabled")).toBe(true);
    fireEvent.click(action);
    expect(invoke.mock.calls.some(([name]) => name === "open_host_sftp" || name === "sftp_begin")).toBe(false);
  });

  it("连接中不重复打开，失败后用新令牌重试，旧会话单独关闭", async () => {
    let reject!: (reason: string) => void;
    const connect = vi.fn().mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }))
      .mockResolvedValue(directory);
    mockApp(connect);
    render(<App />);
    const action = await button("A");
    fireEvent.click(action);
    fireEvent.click(action);
    await waitFor(() => expect(connect).toHaveBeenCalledTimes(1));
    reject("主机指纹校验失败");
    await screen.findByText("主机指纹校验失败");
    fireEvent.click(screen.getByRole("button", { name: "重新连接" }));
    await screen.findByText("已连接");
    expect(invoke).toHaveBeenCalledWith("sftp_close", { sessionId: "session-1" });
    expect(invoke).toHaveBeenCalledWith("sftp_connect", { sessionId: "session-2" });
    expect(connect).toHaveBeenCalledTimes(2);
  });
});
