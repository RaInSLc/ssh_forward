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
const snapshot = (tunnels = [tunnel()]) => ({ path: "C:/app/config.json", version: "0.1.23",
  platform: "win32", supportsPasswordAuth: true, knownHostsPath: "C:/app/known_hosts",
  supervisor: { state: "running" },
  config: { settings: { host_key_policy: "accept_new", connect_timeout_seconds: 10,
    server_alive_interval_seconds: 15, server_alive_count_max: 3, tcp_keep_alive: true,
    compression: false }, hosts: [host], tunnels }, statuses: {} });

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

const waitForHost = () => within(document.querySelector(".host-list") as HTMLElement).findByText("server");

beforeEach(() => {
  cleanup(); localStorage.clear(); invoke.mockReset();
  Object.defineProperty(navigator, "clipboard", { configurable: true,
    value: { writeText: vi.fn().mockResolvedValue(undefined) } });
});

describe("交互可靠性", () => {
  it("编辑 IPv6 回环监听时正确显示并保留地址", async () => {
    const ipv6 = { ...tunnel(), local: { host: "::1", port: 18080 } };
    invoke.mockImplementation(async (command: string) =>
      command === "get_snapshot" ? snapshot([ipv6]) : undefined);
    render(<App />); await waitForHost();
    const cards = document.querySelector(".tunnels-grid") as HTMLElement;
    fireEvent.click(within(cards).getByRole("button", { name: "编辑" }));
    const address = screen.getByLabelText("本地监听地址") as HTMLInputElement;
    expect(address.value).toBe("::1");
    expect(document.querySelector('datalist option[value="::1"]')?.textContent).toContain("IPv6");
    fireEvent.keyDown(screen.getByLabelText("名称 (用于标记区分)"), { key: "Enter" });
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("edit_tunnel",
      expect.objectContaining({ input: expect.objectContaining({ localHost: "::1" }) })));
  });

  it("关闭诊断后旧请求完成不会重新打开，较旧请求也不会覆盖新请求", async () => {
    const closed = deferred<string>(); const first = deferred<string>(); const second = deferred<string>();
    let firstRequest = true;
    invoke.mockImplementation((command: string, payload?: { name?: string }) => {
      if (command === "get_snapshot") return Promise.resolve({
        ...snapshot([tunnel("a", "first"), tunnel("b", "second")]),
        statuses: { first: { state: "error", message: "failed" }, second: { state: "error", message: "failed" } },
      });
      if (command === "get_tunnel_diagnostics" && payload?.name === "first") {
        if (firstRequest) { firstRequest = false; return closed.promise; }
        return first.promise;
      }
      if (command === "get_tunnel_diagnostics") return second.promise;
      return Promise.resolve(undefined);
    });
    render(<App />); await waitForHost();
    const cards = document.querySelector(".tunnels-grid") as HTMLElement;
    fireEvent.click(within(cards).getAllByRole("button", { name: "查看诊断日志" })[0]);
    const closeButtons = within(screen.getByRole("dialog", { name: /诊断日志/ }))
      .getAllByRole("button", { name: "关闭" });
    fireEvent.click(closeButtons[closeButtons.length - 1]);
    await act(async () => { closed.resolve("old"); });
    expect(screen.queryByRole("dialog", { name: /诊断日志/ })).toBeNull();

    fireEvent.click(within(cards).getAllByRole("button", { name: "查看诊断日志" })[0]);
    fireEvent.click(within(cards).getAllByRole("button", { name: "查看诊断日志" })[1]);
    await act(async () => { second.resolve("new"); });
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("new");
    await act(async () => { first.resolve("old-again"); });
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("new");
  });

  it("空闲端口失败保留默认端口并显示真实错误", async () => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") return Promise.resolve(snapshot([]));
      if (command === "get_available_port") return Promise.reject(new Error("bind failed"));
      return Promise.resolve(undefined);
    });
    render(<App />); await waitForHost();
    fireEvent.click(screen.getByRole("button", { name: "+ 新建 Tunnel" }));
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", expect.stringContaining("bind failed"));
    expect((screen.getByLabelText("本地监听端口") as HTMLInputElement).value).toBe("18888");
  });

  it("复制失败不显示已复制，并给出错误通知", async () => {
    vi.mocked(navigator.clipboard.writeText).mockRejectedValue(new Error("denied"));
    const running = { ...snapshot(), statuses: { forward: { state: "running" } } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? running : undefined);
    render(<App />); await waitForHost();
    const cards = document.querySelector(".tunnels-grid") as HTMLElement;
    fireEvent.click(within(cards).getByRole("button", { name: "复制地址" }));
    await screen.findByText(/复制失败.*denied/);
    expect(within(cards).queryByRole("button", { name: /已复制/ })).toBeNull();
  });

  it("快照删除 Tunnel 后自动清理无效选择", async () => {
    let current = snapshot();
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? current : undefined);
    render(<App />); await waitForHost();
    fireEvent.click(screen.getByLabelText("全选"));
    expect(screen.getByText("已选 1 / 1")).toBeTruthy();
    current = snapshot([]);
    fireEvent(document, new Event("visibilitychange"));
    await waitFor(() => expect(screen.getByText("已选 0 / 0")).toBeTruthy());
  });

  it("快照失败后恢复时清除旧错误，并展示 supervisor 异常", async () => {
    let fail = true;
    invoke.mockImplementation(async (command: string) => {
      if (command !== "get_snapshot") return undefined;
      if (fail) throw new Error("snapshot failed");
      return { ...snapshot([]), supervisor: { state: "failed", message: "worker stopped" } };
    });
    render(<App />);
    await screen.findByText(/snapshot failed/);
    fail = false;
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    document.dispatchEvent(new Event("visibilitychange"));
    await screen.findByText("配置已同步");
    expect(screen.queryByText(/snapshot failed/)).toBeNull();
    expect(screen.getByText(/自动重连服务：异常.*worker stopped/)).toBeTruthy();
  });

  it("数字输入使用与后端一致的边界", async () => {
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot([]) : 20000);
    render(<App />); await waitForHost();
    fireEvent.click(within(document.querySelector(".host-list") as HTMLElement)
      .getByRole("button", { name: /server/ }));
    const sshPort = screen.getByLabelText("SSH 端口") as HTMLInputElement;
    expect([sshPort.min, sshPort.max, sshPort.step]).toEqual(["1", "65535", "1"]);
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    const timeout = screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)") as HTMLInputElement;
    const interval = screen.getByLabelText("心跳探针周期 (ServerAliveInterval，秒)") as HTMLInputElement;
    expect([timeout.min, timeout.max]).toEqual(["1", "65535"]);
    expect([interval.min, interval.max]).toEqual(["0", "65535"]);
  });

  it("stopping 状态显示停止中且禁止重复操作", async () => {
    const stopping = { ...snapshot(), statuses: { forward: { state: "stopping" } } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? stopping : undefined);
    render(<App />); await waitForHost();
    const cards = document.querySelector(".tunnels-grid") as HTMLElement;
    const button = within(cards).getByRole("button", { name: "停止中" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(within(cards).getByText("停止中", { selector: ".status" })).toBeTruthy();
  });

  it("有自动任务时显示活跃数、等待数和并发上限", async () => {
    const scheduled = { ...snapshot([]), scheduler: { active: 4, pending: 3, limit: 4 } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? scheduled : undefined);
    render(<App />); await waitForHost();
    expect(screen.getByText("自动任务：活跃 4/4 · 等待 3")).toBeTruthy();
  });

  it("显式校验无效端口和连接参数，不调用保存IPC", async () => {
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot([]) : 20000);
    render(<App />); await waitForHost();
    fireEvent.click(within(document.querySelector(".host-list") as HTMLElement)
      .getByRole("button", { name: /server/ }));
    fireEvent.change(screen.getByLabelText("SSH 端口"), { target: { value: "70000" } });
    fireEvent.submit(screen.getByRole("button", { name: "保存服务器" }).closest("form")!);
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", expect.stringContaining("1 到 65535"));
    expect(invoke.mock.calls.some(([command]) => command === "edit_host")).toBe(false);
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    fireEvent.change(screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)"), { target: { value: "0" } });
    fireEvent.submit(screen.getByRole("button", { name: "保存全局设置" }).closest("form")!);
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", expect.stringContaining("连接超时至少为 1 秒"));
    expect(invoke.mock.calls.some(([command]) => command === "save_settings")).toBe(false);
  });

  it("设置面板可以校验并切换配置路径", async () => {
    invoke.mockImplementation(async (command: string, payload?: { path?: string }) => {
      if (command === "get_snapshot") return snapshot([]);
      if (command === "validate_config") return `valid:${payload?.path}`;
      if (command === "set_config_path") return { ...snapshot([]), path: payload?.path ?? "" };
      return undefined;
    });
    render(<App />); await waitForHost();
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "D:/configs/next.json" } });
    fireEvent.click(screen.getByRole("button", { name: "校验配置" }));
    expect(await screen.findByText("valid:D:/configs/next.json")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "切换配置" }));
    expect(await screen.findByText("配置已切换并设为下次启动默认路径")).toBeTruthy();
    expect(invoke.mock.calls.some(([command, payload]) => command === "set_config_path"
      && payload.path === "D:/configs/next.json")).toBe(true);
  });

  it("新建端口请求返回时不会覆盖随后打开的编辑表单", async () => {
    const port = deferred<number>();
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") return Promise.resolve(snapshot());
      if (command === "get_available_port") return port.promise;
      return Promise.resolve(undefined);
    });
    render(<App />); await waitForHost();
    fireEvent.click(screen.getByRole("button", { name: "+ 新建 Tunnel" }));
    fireEvent.keyDown(document, { key: "Escape" });
    const cards = document.querySelector(".tunnels-grid") as HTMLElement;
    fireEvent.click(within(cards).getByRole("button", { name: "编辑" }));
    await act(async () => { port.resolve(29999); });
    expect((screen.getByLabelText("名称 (用于标记区分)") as HTMLInputElement).value).toBe("forward");
    expect((screen.getByLabelText("本地监听端口") as HTMLInputElement).value).toBe("18080");
  });

  it("配置切换不会被旧轮询覆盖，并立即使用新配置设置", async () => {
    const oldPoll = deferred<ReturnType<typeof snapshot>>();
    let initial = true;
    const next = { ...snapshot([]), path: "D:/new.json", config: {
      ...snapshot([]).config, settings: { ...snapshot([]).config.settings, connect_timeout_seconds: 44 },
    } };
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") {
        if (initial) { initial = false; return Promise.resolve(snapshot()); }
        return oldPoll.promise;
      }
      if (command === "set_config_path") return Promise.resolve(next);
      return Promise.resolve(undefined);
    });
    render(<App />); await waitForHost();
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    document.dispatchEvent(new Event("visibilitychange"));
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "D:/new.json" } });
    fireEvent.click(screen.getByRole("button", { name: "切换配置" }));
    await screen.findByText("配置已切换并设为下次启动默认路径");
    expect((screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)") as HTMLInputElement).value).toBe("44");
    await act(async () => { oldPoll.resolve(snapshot()); });
    expect((screen.getByLabelText("配置文件路径") as HTMLInputElement).value).toBe("D:/new.json");
    expect((screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)") as HTMLInputElement).value).toBe("44");
  });

  it("编辑禁用服务器时保存请求继续携带禁用状态", async () => {
    const disabledHost = { ...host, enabled: false };
    const disabledSnapshot = { ...snapshot([]), config: { ...snapshot([]).config, hosts: [disabledHost] } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? disabledSnapshot : undefined);
    render(<App />); await waitForHost();
    fireEvent.click(within(document.querySelector(".host-list") as HTMLElement).getByRole("button", { name: /server/ }));
    fireEvent.submit(screen.getByRole("button", { name: "保存服务器" }).closest("form")!);
    await waitFor(() => expect(invoke.mock.calls.some(([command]) => command === "edit_host")).toBe(true));
    const call = invoke.mock.calls.find(([command]) => command === "edit_host");
    expect(call?.[1].input.enabled).toBe(false);
  });

  it("点击服务器终端按钮调用 open_host_terminal 并展示提示", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_snapshot") return snapshot([]);
      if (command === "open_host_terminal") return "已在 Windows Terminal 中打开「server」终端";
      return undefined;
    });
    render(<App />); await waitForHost();
    const list = document.querySelector(".host-list") as HTMLElement;
    fireEvent.click(within(list).getByRole("button", { name: "终端" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("open_host_terminal", { name: "server" }));
    expect(await screen.findByText(/Windows Terminal/)).toBeTruthy();
  });
});
