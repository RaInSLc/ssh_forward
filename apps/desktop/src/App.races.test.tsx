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
  version: "0.1.44",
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
  activeInstances: [],
});

beforeEach(() => { cleanup(); localStorage.clear(); invoke.mockReset(); });

describe("P1-4 / P1-5 前端防竞态回归", () => {
  it("切换配置期间按 Esc 关闭弹窗后完成切换，重开设置仍收敛到新配置", async () => {
    const oldPoll = deferred<ReturnType<typeof makeSnapshot>>();
    const switching = deferred<ReturnType<typeof makeSnapshot>>();
    let snapshotCalls = 0;
    invoke.mockImplementation((command: string) => {
      if (command === "get_app_preferences") return Promise.resolve({ closeToTray: true, autoLaunch: false });
      if (command === "set_config_path") return switching.promise;
      if (command === "get_snapshot") {
        snapshotCalls += 1;
        if (snapshotCalls === 1) return Promise.resolve(makeSnapshot("D:/old.json", 10, 1));
        if (snapshotCalls === 2) return oldPoll.promise;
        return Promise.resolve(makeSnapshot("D:/new.json", 48, 2));
      }
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findByText("server");
    // 发起切换前的在途轮询
    document.dispatchEvent(new Event("visibilitychange"));
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "D:/new.json" } });
    fireEvent.click(screen.getByRole("button", { name: "切换配置" }));
    // 切换期间尝试触发轮询（应被切换锁拦截），并按 Esc 关闭弹窗
    const callsDuringSwitch = snapshotCalls;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(snapshotCalls).toBe(callsDuringSwitch);
    fireEvent.keyDown(document, { key: "Escape" });

    await act(async () => { switching.resolve(makeSnapshot("D:/new.json", 48, 2)); });
    await act(async () => { oldPoll.resolve(makeSnapshot("D:/old.json", 10, 1)); });
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    expect((screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)") as HTMLInputElement).value).toBe("48");
    expect((screen.getByLabelText("配置文件路径") as HTMLInputElement).value).toBe("D:/new.json");
  });

  it("Local 填入建议端口后切至 Remote 不得复用建议端口作为本地目标端口", async () => {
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
    await act(async () => { portReq.resolve(32123); });
    expect((screen.getByLabelText("本地监听端口") as HTMLInputElement).value).toBe("32123");

    fireEvent.click(screen.getByRole("button", { name: /远程反向转发/ }));
    const reverseInput = screen.getByLabelText("本地目标端口") as HTMLInputElement;
    expect(reverseInput.value).toBe("");
    fireEvent.change(reverseInput, { target: { value: "9876" } });
    fireEvent.change(screen.getByLabelText("名称 (用于标记区分)"), { target: { value: "rev-web" } });
    fireEvent.change(screen.getByLabelText("连接目标服务器"), { target: { value: "server" } });
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_tunnel",
      expect.objectContaining({ input: expect.objectContaining({ localPort: 9876, kind: "remote" }) })));
  });
});
