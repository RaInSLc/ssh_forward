import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "./App";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));

const host = { id: "host-1", name: "server", hostname: "example.test", port: 22,
  username: "user", auth: { type: "ssh_agent" }, enabled: true };
const tunnel = (id = "tunnel-1", name = "forward") => ({ id, name, host_id: host.id, type: "local",
  local: { host: "127.0.0.1", port: 18080 }, remote: { host: "127.0.0.1", port: 80 },
  auto_open_browser: false, enabled: true });
const snapshot = (statuses: Record<string, unknown> = {}, tunnels = [tunnel()]) => ({
  path: "C:/app/config.json", version: "0.1.23", platform: "win32",
  supportsPasswordAuth: true, knownHostsPath: "C:/app/known_hosts",
  supervisor: { state: "running" },
  config: { settings: { host_key_policy: "accept_new", connect_timeout_seconds: 10,
    server_alive_interval_seconds: 15, server_alive_count_max: 3, tcp_keep_alive: true,
    compression: false }, hosts: [host], tunnels }, statuses });

const waitForHost = () => within(document.querySelector(".host-list") as HTMLElement).findByText("server");
const closeDialog = (dialog: HTMLElement) => {
  const buttons = within(dialog).getAllByRole("button", { name: "关闭" });
  fireEvent.click(buttons[buttons.length - 1]);
};

beforeEach(() => {
  cleanup(); localStorage.clear(); invoke.mockReset();
});

describe("连接异常统一弹窗", () => {
  it("全部掉线合并显示，一次关闭整批且重复快照不再弹出", async () => {
    const failed = { state: "reconnecting", message: "reset", alertKind: "networkError" };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot"
      ? snapshot({ forward: failed, second: failed, idle: { state: "stopped" } },
        [tunnel(), tunnel("tunnel-2", "second"), tunnel("tunnel-3", "idle")]) : undefined);
    render(<App />); await waitForHost();
    const dialog = await screen.findByRole("dialog", { name: "连接异常：全部转发连接异常" });
    expect(within(dialog).getByText("全部 2 个转发连接异常")).toBeTruthy();
    expect(within(dialog).getByRole("list", { name: "受影响的转发" }).children).toHaveLength(2);
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    fireEvent.click(within(dialog).getByRole("button", { name: "全部关闭" }));
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("跨轮询掉线更新同一弹窗，混合异常保留逐项原因和暂停状态", async () => {
    const failed = { state: "reconnecting", message: "reset", alertKind: "networkError" };
    let statuses: Record<string, unknown> = { forward: failed, second: { state: "running" }, third: { state: "running" } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot"
      ? snapshot(statuses, [tunnel(), tunnel("tunnel-2", "second"), tunnel("tunnel-3", "third")]) : undefined);
    render(<App />); await waitForHost();
    const initial = await screen.findByRole("dialog", { name: /网络异常/ });
    statuses = { ...statuses, second: { state: "paused", message: "refused", alertKind: "sshUnreachable" } };
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    const dialog = await screen.findByRole("dialog", { name: "连接异常：2 个转发连接异常" });
    expect(dialog).toBe(initial);
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(within(dialog).getByText(/1 个转发自动重连已暂停/)).toBeTruthy();
    expect(within(dialog).getByText("reset")).toBeTruthy();
    expect(within(dialog).getByText("refused")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "全部关闭" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("未关闭弹窗移除恢复和删除的转发，全部恢复时自动关闭", async () => {
    const failed = { state: "reconnecting", message: "reset", alertKind: "networkError" };
    let statuses: Record<string, unknown> = { forward: failed, second: failed };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot"
      ? snapshot(statuses, [tunnel(), tunnel("tunnel-2", "second")]) : undefined);
    render(<App />); await waitForHost();
    await screen.findByRole("dialog", { name: /全部转发连接异常/ });
    statuses = { forward: { state: "running" }, second: failed };
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    const dialog = await screen.findByRole("dialog", { name: "连接异常：网络异常" });
    expect(within(dialog).getByText("second")).toBeTruthy();
    expect(within(dialog).queryByText("forward")).toBeNull();
    statuses = { forward: { state: "running" } };
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("汇总中可打开指定转发诊断，不再接着弹出其他告警", async () => {
    const failed = { state: "reconnecting", message: "reset", alertKind: "networkError" };
    invoke.mockImplementation(async (command: string, payload?: { name?: string }) => {
      if (command === "get_snapshot") return snapshot({ forward: failed, second: failed },
        [tunnel(), tunnel("tunnel-2", "second")]);
      if (command === "get_tunnel_diagnostics") return `diag:${payload?.name}`;
    });
    render(<App />); await waitForHost();
    const dialog = await screen.findByRole("dialog", { name: /全部转发连接异常/ });
    fireEvent.click(within(dialog).getByRole("button", { name: "查看 second 的诊断日志" }));
    expect(await screen.findByText("diag:second")).toBeTruthy();
    expect(screen.queryByRole("dialog", { name: /连接异常/ })).toBeNull();
    expect(invoke).toHaveBeenCalledWith("get_tunnel_diagnostics", { name: "second" });
  });

  it("reconnecting 告警弹统一弹窗，同一告警不重复弹出", async () => {
    let call = 0;
    invoke.mockImplementation(async (command: string) => {
      if (command !== "get_snapshot") return undefined;
      call += 1;
      return snapshot({ forward: { state: "reconnecting",
        message: "Connection timed out\n约 4 秒后重试", alertKind: "sshUnreachable" } });
    });
    render(<App />); await waitForHost();
    const dialog = await screen.findByRole("dialog", { name: /连接异常：SSH 无法连接/ });
    expect(within(dialog).getByText(/自动重试恢复/)).toBeTruthy();
    closeDialog(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // 触发下一次轮询，同一条告警不应再弹
    fireEvent(document, new Event("visibilitychange"));
    await waitFor(() => expect(call).toBeGreaterThanOrEqual(2));
    await new Promise((done) => setTimeout(done, 50));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("同一次故障的倒计时和错误原文变化不重复弹，重试进入 starting 也不重置", async () => {
    const states = [
      { state: "reconnecting", message: "Connection timed out\n约 2 秒后重试", alertKind: "sshUnreachable" },
      { state: "reconnecting", message: "Connection timed out\n约 1 秒后重试", alertKind: "sshUnreachable" },
      { state: "starting" },
      { state: "reconnecting", message: "No route to host\n约 4 秒后重试", alertKind: "sshUnreachable" },
    ];
    let index = 0;
    invoke.mockImplementation(async (command: string) => command === "get_snapshot"
      ? snapshot({ forward: states[Math.min(index++, states.length - 1)] }) : undefined);
    render(<App />); await waitForHost();
    closeDialog(await screen.findByRole("dialog", { name: /连接异常/ }));
    for (let next = 2; next <= states.length; next += 1) {
      await act(async () => { fireEvent(document, new Event("visibilitychange")); });
      await waitFor(() => expect(index).toBe(next));
      expect(screen.queryByRole("dialog", { name: /连接异常/ })).toBeNull();
    }
  });

  it("暂停重连仅额外提醒一次，重复快照不再弹出", async () => {
    const reconnecting = { state: "reconnecting", message: "Connection timed out\n约 1 秒后重试", alertKind: "sshUnreachable" };
    const paused = { state: "paused", message: "自动重连已暂停：连续失败 8 次。\nNo route to host\n请手动重试。", alertKind: "sshUnreachable" };
    let current = reconnecting;
    let calls = 0;
    invoke.mockImplementation(async (command: string) => {
      if (command !== "get_snapshot") return undefined;
      calls += 1;
      return snapshot({ forward: current });
    });
    render(<App />); await waitForHost();
    closeDialog(await screen.findByRole("dialog", { name: /连接异常/ }));
    current = paused;
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    const dialog = await screen.findByRole("dialog", { name: /连接异常/ });
    expect(within(dialog).getByText(/恢复后需手动重试/)).toBeTruthy();
    closeDialog(dialog);
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    await waitFor(() => expect(calls).toBeGreaterThanOrEqual(3));
    expect(screen.queryByRole("dialog", { name: /连接异常/ })).toBeNull();
  });

  it.each([
    ["forwardingDenied", "转发请求被拒绝", "administratively prohibited", "转发权限"],
    ["remoteBindFailed", "远端绑定未成功", "remote port forwarding failed", "远端端口占用"],
    ["localBindFailed", "本地监听未成功", "bind: address already in use", "本机端口"],
    ["remoteServiceDown", "转发目标连接失败", "open failed: connect failed", "由本机连接服务"],
    ["channelOpenFailed", "转发通道打开失败", "channel open failed", "诊断日志"],
  ])("暂停时按 %s 给出具体标题和排查方向", async (alertKind, title, message, hint) => {
    invoke.mockImplementation(async (command: string) => command === "get_snapshot"
      ? snapshot({ forward: { state: "paused", message, alertKind } }) : undefined);
    render(<App />); await waitForHost();
    const dialog = await screen.findByRole("dialog", { name: `连接异常：${title}` });
    expect(within(dialog).getByText(/手动重试/)).toBeTruthy();
    expect(dialog.textContent).toContain(message);
    expect(dialog.textContent).toContain(hint);
    expect(dialog.textContent).not.toContain("对端服务丢失");
  });

  it("恢复 running 后再次发生相同错误会重新弹窗", async () => {
    const states: Record<string, unknown>[] = [
      { forward: { state: "running" } },
      { forward: { state: "reconnecting", message: "reset", alertKind: "networkError" } },
      { forward: { state: "running" } },
      { forward: { state: "reconnecting", message: "reset", alertKind: "networkError" } },
    ];
    let index = 0;
    invoke.mockImplementation(async (command: string) => {
      if (command !== "get_snapshot") return undefined;
      const statuses = states[Math.min(index, states.length - 1)];
      index += 1;
      return snapshot(statuses);
    });
    render(<App />); await waitForHost();
    fireEvent(document, new Event("visibilitychange"));
    const dialog = await screen.findByRole("dialog", { name: /连接异常：网络异常/ });
    closeDialog(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    await waitFor(() => expect(index).toBeGreaterThanOrEqual(3));
    await act(async () => { fireEvent(document, new Event("visibilitychange")); });
    await screen.findByRole("dialog", { name: /连接异常：网络异常/ });
  });

  it("弹窗内可打开该隧道的诊断日志", async () => {
    invoke.mockImplementation(async (command: string, payload?: { name?: string }) => {
      if (command === "get_snapshot") return snapshot({ forward: { state: "reconnecting",
        message: "refused", alertKind: "remoteServiceDown" } });
      if (command === "get_tunnel_diagnostics") return `diag:${payload?.name}`;
      return undefined;
    });
    render(<App />); await waitForHost();
    fireEvent.click(await within(screen.getByRole("dialog")).findByRole("button", { name: "查看诊断日志" }));
    expect(await screen.findByText("diag:forward")).toBeTruthy();
    expect(screen.queryByRole("dialog", { name: /连接异常/ })).toBeNull();
  });

  it("隧道卡片上的诊断按钮不受弹窗影响", async () => {
    invoke.mockImplementation(async (command: string, payload?: { name?: string }) => {
      if (command === "get_snapshot") return snapshot({ forward: { state: "reconnecting",
        message: "refused", alertKind: "remoteServiceDown" } });
      if (command === "get_tunnel_diagnostics") return `diag:${payload?.name}`;
      return undefined;
    });
    render(<App />); await waitForHost();
    // 隧道卡片（error-action-btn）上的诊断按钮
    const cards = document.querySelector(".tunnels-grid") as HTMLElement;
    const cardButton = within(cards).getAllByRole("button", { name: "查看诊断日志" })
      .find((button) => button.className === "error-action-btn");
    fireEvent.click(cardButton!);
    expect(await screen.findByText("diag:forward")).toBeTruthy();
  });
});
