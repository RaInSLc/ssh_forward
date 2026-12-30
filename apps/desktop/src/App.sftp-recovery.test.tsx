import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "./App";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));

const jump = {
  id: "a", name: "A", hostname: "a.example.test", port: 22, username: "guest",
  enabled: true, auth: { type: "ssh_agent" },
};
const host = { ...jump, id: "b", name: "B", hostname: "b.example.test", jump_host_id: "a" };
const snapshot = {
  path: "fixture/site.json", configGeneration: 7, configEpoch: 3, version: "0.1.60",
  supervisor: { state: "running" }, statuses: {},
  config: { settings: { host_key_policy: "strict", connect_timeout_seconds: 10,
    server_alive_interval_seconds: 15, server_alive_count_max: 3, tcp_keep_alive: true, compression: false },
    hosts: [jump, host], tunnels: [] },
};
const selectors = { id: "b", expectedPath: snapshot.path, expectedGeneration: 7, expectedEpoch: 3 };
const retry = { ...selectors, expectedSession: "session-1" };
const remote = { path: "/dest", parent: "/", roots: [], entries: [] };
const local = { path: "D:\\files", parent: null, roots: [], entries: ["one", "two"].map((name) => ({
  name, kind: "file", size: 8, modified: 123,
})) };
const uncertain = { code: "uncertain", message: "待核对", receipt: "proof" };
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const click = (name: string) => fireEvent.click(button(name));
const commands = (name: string) => invoke.mock.calls.filter(([command]) => name === command);
const tick = async () => {
  await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
};

async function open() {
  const group = await screen.findByRole("group", { name: "B 的连接方式" });
  fireEvent.click(within(group).getByRole("button", { name: "SFTP" }));
  await screen.findByText("已连接");
  await screen.findByLabelText("选择 one");
}

async function fixture() {
  let count = 0;
  const read = vi.fn().mockResolvedValue(snapshot);
  const connect = vi.fn().mockResolvedValue(remote);
  const transfer = vi.fn().mockRejectedValue(uncertain);
  invoke.mockImplementation(async (name, args) => {
    switch (name) {
      case "get_snapshot": return read();
      case "sftp_begin": return "session-" + (++count);
      case "sftp_connect": return connect();
      case "sftp_list":
        if (!args.remote) return local;
        return commands("sftp_check_transfer").length ? { ...remote, entries: [local.entries[0]] } : remote;
      case "sftp_transfer": return transfer();
      case "sftp_status": return { connected: true, progress: null };
      case "sftp_check_transfer": return {
        id: args.transfer.id, scanning: false, bytes: 8, total: 8, items: 1, finished: 1,
      };
    }
  });
  render(<App />);
  await open();
  return { read, connect, transfer };
}

beforeEach(() => {
  localStorage.clear();
  invoke.mockReset();
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("SFTP 配置校验中断", () => {
  it("连续读取失败关闭一次，配置恢复后只允许手动重连，再按原回执核对", async () => {
    const { read } = await fixture();
    fireEvent.click(screen.getByLabelText("选择 one"));
    click("上传");
    await waitFor(() => expect(button("核对目标 one").disabled).toBe(false));
    read.mockRejectedValueOnce("暂时无法读取").mockRejectedValueOnce("仍不可读");
    await tick();
    await tick();
    expect(screen.getByText("暂时无法验证配置")).toBeTruthy();
    expect(commands("sftp_close")).toEqual([["sftp_close", { sessionId: "session-1" }]]);
    for (const name of ["连接", "重新连接", "SSH 命令行", "SFTP 命令行", "核对目标 one"]) {
      expect(button(name).disabled).toBe(true);
      click(name);
    }
    await tick();
    await tick();
    expect(screen.getByText("配置已恢复读取")).toBeTruthy();
    expect(button("重新连接").disabled).toBe(false);
    expect(button("核对目标 one").disabled).toBe(true);
    expect(commands("sftp_begin")).toEqual([["sftp_begin", selectors]]);
    click("重新连接");
    await waitFor(() => expect(button("核对目标 one").disabled).toBe(false));
    expect(commands("sftp_begin")[1][1]).toEqual(retry);
    expect(commands("sftp_check_transfer")).toHaveLength(0);
    click("核对目标 one");
    await screen.findByText(/目标已核对/);
    expect(invoke).toHaveBeenCalledWith("sftp_check_transfer", expect.objectContaining({
      sessionId: "session-2", receipt: "proof",
      transfer: expect.objectContaining({ name: "one", localDir: local.path, remoteDir: remote.path }),
    }));
    expect(commands("sftp_transfer")).toHaveLength(1);
  });

  it("正在运行时中断，后项保持暂停，指纹验证失败后多次重连仍绑定首次会话", async () => {
    const { read, connect, transfer } = await fixture();
    let fail!: (failure: unknown) => void;
    transfer.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
    for (const name of ["one", "two"]) fireEvent.click(screen.getByLabelText("选择 " + name));
    click("上传");
    await waitFor(() => expect(transfer).toHaveBeenCalledTimes(1));
    read.mockRejectedValueOnce("配置不可读");
    await tick();
    expect(button("恢复 two").disabled).toBe(true);
    await tick();
    expect(button("连接").disabled).toBe(true);
    await act(async () => fail({ ...uncertain, disconnected: true }));
    connect.mockRejectedValueOnce("主机指纹校验失败");
    click("连接");
    await screen.findByText("主机指纹校验失败");
    expect(button("核对目标 one").disabled).toBe(true);
    click("重新连接");
    await screen.findByText("已连接");
    expect(commands("sftp_begin").map(([, args]) => args)).toEqual([selectors, retry, retry]);
    expect(button("恢复 two").disabled).toBe(false);
    expect(commands("sftp_check_transfer")).toHaveLength(0);
    expect(transfer).toHaveBeenCalledTimes(1);
  });

  it("请求排队时一次与成功重读合并的失败也会中断，且不自动重连", async () => {
    const { read } = await fixture();
    let reject!: (reason: string) => void;
    read.mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
    await tick();
    await tick();
    await act(async () => reject("超时"));
    expect(read).toHaveBeenCalledTimes(3);
    expect(commands("sftp_close")).toHaveLength(1);
    expect(commands("sftp_begin")).toHaveLength(1);
    expect(screen.getByText("配置已恢复读取")).toBeTruthy();
  });

  it.each([
    ["路径", { path: "other/config.json" }],
    ["配置代次", { configGeneration: 8 }],
    ["切换代次", { configEpoch: 4 }],
    ["目标主机", { config: { ...snapshot.config, hosts: [jump, { ...host, username: "other" }] } }],
    ["跳板机", { config: { ...snapshot.config, hosts: [{ ...jump, hostname: "other.example.test" }, host] } }],
  ] as const)("%s 变更后即使读回原值也永久禁用，返回后才能新开页面", async (_, changed) => {
    const { read } = await fixture();
    read.mockRejectedValueOnce("暂时无法读取").mockResolvedValueOnce({ ...snapshot, ...changed });
    await tick();
    await tick();
    await tick();
    expect(screen.getByText("配置已变化")).toBeTruthy();
    expect(button("连接").disabled).toBe(true);
    expect(button("SSH 命令行").disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "重新连接" })).toBeNull();
    expect(commands("sftp_begin")).toHaveLength(1);
    click("返回服务器列表");
    await open();
    expect(commands("sftp_begin")[1][1]).toEqual(selectors);
  });

  it("相同快照但后台发现原始修订不符，拒绝后不再提供重连", async () => {
    const { read, connect } = await fixture();
    read.mockRejectedValueOnce("暂时无法读取");
    await tick();
    await tick();
    connect.mockRejectedValueOnce({ stale: true });
    click("重新连接");
    await screen.findByText("配置已变化");
    await tick();
    expect(button("连接").disabled).toBe(true);
    expect(button("SFTP 命令行").disabled).toBe(true);
    expect(commands("sftp_begin")).toHaveLength(2);
    expect(commands("sftp_transfer")).toHaveLength(0);
  });
});
