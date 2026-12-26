import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({
  check: vi.fn().mockResolvedValue(null),
}));

const deferred = <T,>() => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => { resolve = res; });
  return { promise, resolve };
};

const makeSnapshot = (path: string, timeout: number, generation: number) => ({
  path,
  version: "0.1.43",
  platform: "windows",
  supportsPasswordAuth: true,
  stopEpoch: 0,
  configGeneration: generation,
  supervisor: { state: "running" as const },
  config: {
    settings: {
      host_key_policy: "accept_new" as const,
      connect_timeout_seconds: timeout,
      server_alive_interval_seconds: 15,
      server_alive_count_max: 3,
      tcp_keep_alive: true,
      compression: false,
    },
    hosts: [{ id: "h1", name: "server", hostname: "example.test", port: 22, username: "user", auth: { type: "ssh_agent" as const }, enabled: true }],
    tunnels: [],
  },
  statuses: {},
});

beforeEach(() => { cleanup(); localStorage.clear(); invoke.mockReset(); });

describe("P1-4 / P1-5 前端防竞态回归", () => {
  it("切换配置期间发出的旧轮询晚到不得覆盖新配置", async () => {
    const oldPoll = deferred<ReturnType<typeof makeSnapshot>>();
    const switching = deferred<ReturnType<typeof makeSnapshot>>();
    let pollCount = 0;
    invoke.mockImplementation((command: string) => {
      if (command === "get_app_preferences") return Promise.resolve({ closeToTray: true, autoLaunch: false });
      if (command === "set_config_path") return switching.promise;
      if (command === "get_snapshot") {
        pollCount += 1;
        return pollCount === 1 ? Promise.resolve(makeSnapshot("D:/old.json", 10, 1)) : oldPoll.promise;
      }
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "D:/new.json" } });
    fireEvent.click(screen.getByRole("button", { name: "切换配置" }));
    await act(async () => { switching.resolve(makeSnapshot("D:/new.json", 48, 2)); });
    await screen.findByText("配置已切换并设为下次启动默认路径");
    await act(async () => { oldPoll.resolve(makeSnapshot("D:/old.json", 10, 1)); });
    expect((screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)") as HTMLInputElement).value).toBe("48");
  });

  it("建议端口晚到时不得覆盖用户手填端口或 Remote 模式目标端口", async () => {
    const portReq = deferred<number>();
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") return Promise.resolve(makeSnapshot("D:/a.json", 10, 1));
      if (command === "get_available_port") return portReq.promise;
      return Promise.resolve(undefined);
    });
    localStorage.setItem("ssh-forward-advanced-mode", "true");
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: /\+ 新建 Tunnel/ }));
    fireEvent.click(screen.getByRole("button", { name: /远程反向转发/ }));
    fireEvent.change(screen.getByLabelText("本地目标端口"), { target: { value: "9876" } });
    await act(async () => { portReq.resolve(32123); });
    expect((screen.getByLabelText("本地目标端口") as HTMLInputElement).value).toBe("9876");
    fireEvent.change(screen.getByLabelText("名称 (用于标记区分)"), { target: { value: "rev-web" } });
    fireEvent.change(screen.getByLabelText("连接目标服务器"), { target: { value: "server" } });
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_tunnel",
      expect.objectContaining({ input: expect.objectContaining({ localPort: 9876, kind: "remote" }) })));
  });
});
