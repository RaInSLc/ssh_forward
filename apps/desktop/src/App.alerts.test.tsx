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

  it("paused 告警提示手动重试，并对端服务丢失给出对应标题", async () => {
    invoke.mockImplementation(async (command: string) => command === "get_snapshot"
      ? snapshot({ forward: { state: "paused",
          message: "remote port forwarding failed", alertKind: "remoteServiceDown" } })
      : undefined);
    render(<App />); await waitForHost();
    const dialog = await screen.findByRole("dialog", { name: /连接异常：对端服务丢失/ });
    expect(within(dialog).getByText(/手动重试/)).toBeTruthy();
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
