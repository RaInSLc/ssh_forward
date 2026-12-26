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

  it("切至 Local 修改地址和端口后再切回 Remote 保持原 Remote 完整端点不变", async () => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") return Promise.resolve(makeSnapshot("D:/a.json", 10, 1));
      if (command === "get_available_port") return Promise.resolve(32123);
      return Promise.resolve(undefined);
    });
    localStorage.setItem("ssh-forward-advanced-mode", "true");
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: /\+ 新建 Tunnel/ }));
    fireEvent.click(screen.getByRole("button", { name: /远程反向转发/ }));
    fireEvent.change(screen.getByLabelText("本地目标地址"), { target: { value: "127.0.0.2" } });
    fireEvent.change(screen.getByLabelText("本地目标端口"), { target: { value: "9020" } });
    fireEvent.change(screen.getByLabelText(/远程绑定端口/), { target: { value: "8824" } });

    fireEvent.click(screen.getByRole("button", { name: /本地端口转发/ }));
    fireEvent.change(screen.getByLabelText("本地监听地址"), { target: { value: "127.0.0.1" } });
    fireEvent.change(screen.getByLabelText("远端目标端口"), { target: { value: "8121" } });

    fireEvent.click(screen.getByRole("button", { name: /远程反向转发/ }));
    expect((screen.getByLabelText("本地目标地址") as HTMLInputElement).value).toBe("127.0.0.2");
    expect((screen.getByLabelText("本地目标端口") as HTMLInputElement).value).toBe("9020");
    expect((screen.getByLabelText(/远程绑定端口/) as HTMLInputElement).value).toBe("8824");
    expect(screen.queryByText(/8121/)).toBeNull();
    expect(screen.getByText(/127\.0\.0\.1:8824.*127\.0\.0\.2:9020/)).toBeTruthy();
  });

  it("校验配置期间按 Esc 关闭弹窗后重开设置，按钮恢复可用", async () => {
    const validateReq = deferred<string>();
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") return Promise.resolve(makeSnapshot("D:/a.json", 10, 1));
      if (command === "validate_config") return validateReq.promise;
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    const validateBtn = screen.getByRole("button", { name: "校验配置" }) as HTMLButtonElement;
    fireEvent.click(validateBtn);
    expect(validateBtn.disabled).toBe(true);

    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    expect((screen.getByRole("button", { name: "校验配置" }) as HTMLButtonElement).disabled).toBe(false);
    expect((screen.getByRole("button", { name: "切换配置" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("同名新行不会借用已移除旧实例的运行中状态", async () => {
    const snap = {
      ...makeSnapshot("D:/a.json", 10, 1),
      config: {
        settings: makeSnapshot("D:/a.json", 10, 1).config.settings,
        hosts: [{ id: "h1", name: "server", hostname: "10.0.0.1", port: 22, username: "ops", auth: { type: "password" }, enabled: true }],
        tunnels: [{ id: "t-new", name: "web", host_id: "h1", type: "local", local: { host: "127.0.0.1", port: 19000 }, remote: { host: "127.0.0.1", port: 80 }, gateway_ports: false, auto_open_browser: false, enabled: true }],
      },
      statuses: { web: { state: "running", startedAtMs: Date.now() } },
      statusesById: {},
      activeInstances: [{ instanceId: 7, tunnelId: "t-old", tunnelKind: "local", name: "web", localListen: "127.0.0.1:18000", targetSummary: "127.0.0.1:80", listenEndpoint: "127.0.0.1:18000", targetEndpoint: "127.0.0.1:80", state: "running", removedFromConfig: true }],
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_snapshot") return Promise.resolve(snap);
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findAllByText("web");
    expect(screen.getByRole("button", { name: "停止实例" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "停止" })).toBeNull();
    expect(screen.getAllByRole("button", { name: "启动" }).length).toBeGreaterThan(0);
  });

  it("导入主机后若外部设置已变为严格策略，旧设置草稿仍以旧修订被拒而非覆盖新策略", async () => {
    let snapCalls = 0;
    const oldSnap = makeSnapshot("D:/a.json", 10, 1);
    const strictSnap = {
      ...makeSnapshot("D:/a.json", 48, 2),
      config: {
        ...makeSnapshot("D:/a.json", 48, 2).config,
        settings: { ...makeSnapshot("D:/a.json", 48, 2).config.settings, host_key_policy: "strict" as const },
      },
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_app_preferences") return Promise.resolve({ closeToTray: true, autoLaunch: false });
      if (command === "get_snapshot") {
        snapCalls += 1;
        return Promise.resolve(snapCalls === 1 ? oldSnap : strictSnap);
      }
      if (command === "import_ssh_config_hosts") {
        return Promise.resolve([{ name: "imported", hostname: "10.0.0.5", port: 22, username: "ops" }]);
      }
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    fireEvent.change(screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)"), { target: { value: "13" } });
    fireEvent.click(screen.getByRole("button", { name: "从 ~/.ssh/config 导入" }));
    await screen.findByRole("button", { name: "导入" });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_host", expect.anything()));
    fireEvent.click(screen.getByRole("button", { name: "保存全局设置" }));
    await screen.findByText(/策略或其他设置已在外部变更/);
    expect(invoke).not.toHaveBeenCalledWith("save_settings", expect.anything());
  });

  it("同窗口从甲切到乙并外部改乙为严格策略后导入主机，旧设置草稿仍以旧修订提交而被拒", async () => {
    const snapA = {
      ...makeSnapshot("D:/a.json", 48, 1),
      config: { ...makeSnapshot("D:/a.json", 48, 1).config, settings: { ...makeSnapshot("D:/a.json", 48, 1).config.settings, host_key_policy: "strict" as const } },
    };
    const snapBInitial = makeSnapshot("D:/b.json", 10, 2);
    const snapBStrict = {
      ...makeSnapshot("D:/b.json", 48, 3),
      config: { ...makeSnapshot("D:/b.json", 48, 3).config, settings: { ...makeSnapshot("D:/b.json", 48, 3).config.settings, host_key_policy: "strict" as const } },
    };
    let getSnapCount = 0;
    invoke.mockImplementation((command: string) => {
      if (command === "get_app_preferences") return Promise.resolve({ closeToTray: true, autoLaunch: false });
      if (command === "get_snapshot") {
        getSnapCount += 1;
        return Promise.resolve(getSnapCount === 1 ? snapA : snapBStrict);
      }
      if (command === "set_config_path") return Promise.resolve(snapBInitial);
      if (command === "import_ssh_config_hosts") return Promise.resolve([{ name: "h2", hostname: "10.0.0.6", port: 22, username: "ops" }]);
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "D:/b.json" } });
    fireEvent.click(screen.getByRole("button", { name: "切换配置" }));
    await waitFor(() => expect((screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)") as HTMLInputElement).value).toBe("10"));
    fireEvent.change(screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)"), { target: { value: "13" } });
    fireEvent.click(screen.getByRole("button", { name: "从 ~/.ssh/config 导入" }));
    await screen.findByRole("button", { name: "导入" });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_host", expect.anything()));
    fireEvent.click(screen.getByRole("button", { name: "保存全局设置" }));
    await screen.findByText(/策略或其他设置已在外部变更/);
    expect(invoke).not.toHaveBeenCalledWith("save_settings", expect.anything());
  });

  it("同窗口从甲切到乙且无外部修改时，编辑超时并导入主机后可携带新修订保存", async () => {
    const snapA = makeSnapshot("D:/a.json", 48, 1);
    const snapB = makeSnapshot("D:/b.json", 10, 2);
    const snapBAfterImport = makeSnapshot("D:/b.json", 10, 3);
    let getSnapCount = 0;
    invoke.mockImplementation((command: string) => {
      if (command === "get_app_preferences") return Promise.resolve({ closeToTray: true, autoLaunch: false });
      if (command === "get_snapshot") {
        getSnapCount += 1;
        return Promise.resolve(getSnapCount === 1 ? snapA : snapBAfterImport);
      }
      if (command === "set_config_path") return Promise.resolve(snapB);
      if (command === "import_ssh_config_hosts") return Promise.resolve([{ name: "h2", hostname: "10.0.0.6", port: 22, username: "ops" }]);
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    fireEvent.change(screen.getByLabelText("配置文件路径"), { target: { value: "D:/b.json" } });
    fireEvent.click(screen.getByRole("button", { name: "切换配置" }));
    await waitFor(() => expect((screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)") as HTMLInputElement).value).toBe("10"));
    fireEvent.change(screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)"), { target: { value: "13" } });
    fireEvent.click(screen.getByRole("button", { name: "从 ~/.ssh/config 导入" }));
    await screen.findByRole("button", { name: "导入" });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_host", expect.anything()));
    fireEvent.click(screen.getByRole("button", { name: "保存全局设置" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("save_settings",
      expect.objectContaining({ expectedPath: "D:/b.json", expectedGeneration: 3 })));
  });

  it("未编辑设置被轮询回填后仅改超时，外部恢复严格策略并导入主机时拒绝覆盖", async () => {
    const strictSnap = (gen: number) => ({
      ...makeSnapshot("D:/b.json", 48, gen),
      config: { ...makeSnapshot("D:/b.json", 48, gen).config, settings: { ...makeSnapshot("D:/b.json", 48, gen).config.settings, host_key_policy: "strict" as const } },
    });
    const acceptSnap = makeSnapshot("D:/b.json", 48, 3);
    let snapIdx = 0;
    const seq = [strictSnap(2), acceptSnap, strictSnap(4), strictSnap(5)];
    invoke.mockImplementation((command: string) => {
      if (command === "get_app_preferences") return Promise.resolve({ closeToTray: true, autoLaunch: false });
      if (command === "get_snapshot") {
        const s = seq[Math.min(snapIdx, seq.length - 1)];
        snapIdx += 1;
        return Promise.resolve(s);
      }
      if (command === "import_ssh_config_hosts") return Promise.resolve([{ name: "h3", hostname: "10.0.0.7", port: 22, username: "ops" }]);
      return Promise.resolve(undefined);
    });
    render(<App />);
    await screen.findByText("server");
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    // 轮询 1：未编辑状态回填为 accept_new (gen 3)
    document.dispatchEvent(new Event("visibilitychange"));
    await waitFor(() => expect((screen.getByLabelText(/主机密钥校验策略/) as HTMLSelectElement).value).toBe("accept_new"));
    // 用户仅修改超时
    fireEvent.change(screen.getByLabelText("连接超时时间 (ConnectTimeout，秒)"), { target: { value: "13" } });
    // 轮询 2：外部恢复为 strict (gen 4)
    document.dispatchEvent(new Event("visibilitychange"));
    await waitFor(() => expect(snapIdx).toBeGreaterThanOrEqual(3));
    // 导入主机后，不应把修订推进到 5 去覆盖 strict
    fireEvent.click(screen.getByRole("button", { name: "从 ~/.ssh/config 导入" }));
    await screen.findByRole("button", { name: "导入" });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_host", expect.anything()));
    fireEvent.click(screen.getByRole("button", { name: "保存全局设置" }));
    await screen.findByText(/策略或其他设置已在外部变更/);
    expect(invoke).not.toHaveBeenCalledWith("save_settings", expect.anything());
  });

  it("初读完成前打开设置且未编辑，回填后可直接点击保存", async () => {
    const firstSnap = deferred<ReturnType<typeof makeSnapshot>>();
    invoke.mockImplementation((command: string) => {
      if (command === "get_app_preferences") return Promise.resolve({ closeToTray: true, autoLaunch: false });
      if (command === "get_snapshot") return firstSnap.promise;
      return Promise.resolve(undefined);
    });
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "全局网络与保活设置" }));
    await act(async () => { firstSnap.resolve(makeSnapshot("D:/first.json", 32, 1)); });
    await waitFor(() => expect((screen.getByLabelText("配置文件路径") as HTMLInputElement).value).toBe("D:/first.json"));
    fireEvent.click(screen.getByRole("button", { name: "保存全局设置" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("save_settings",
      expect.objectContaining({ expectedPath: "D:/first.json", expectedGeneration: 1 })));
  });
});
