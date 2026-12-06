import { beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "./App";
import { clickSubmit } from "./testFormActions";

// vi.hoisted 保证 mock 句柄在 vi.mock 工厂（会被提升到 import 之前）执行时已初始化。
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));

/* ------------------------------------------------------------------ */
/* 夹具                                                                */
/* ------------------------------------------------------------------ */

const HOST_NAME = "prod-bastion";

/** 主机夹具：高级字段全部为非默认值，这样「被清空」与「被保留」可明确区分。 */
const makeHost = () => ({
  id: "host-1",
  name: HOST_NAME,
  hostname: "10.0.0.5",
  port: 22,
  username: "deploy",
  auth: { type: "ssh_agent" },
  jump_host_id: "host-jump",
  proxy_command: "nc %h %p",
  identities_only: false,
  certificate_file: "/home/deploy/.ssh/id_ed25519-cert.pub",
  compression: true,
  custom_options: ["ServerAliveCountMax=9"],
  enabled: true,
});

/** 反向转发隧道：用于验证基础模式编辑与 Remote 展示语义。 */
const makeRemoteTunnel = () => ({
  id: "tunnel-remote",
  name: "expose-web",
  host_id: "host-1",
  type: "remote",
  local: { host: "127.0.0.1", port: 3000 },
  remote: { host: "0.0.0.0", port: 8080 },
  gateway_ports: true,
  custom_options: ["ExitOnForwardFailure=yes"],
  auto_open_browser: false,
  enabled: true,
});

const makeSnapshot = (tunnels: unknown[] = []) => ({
  path: "C:/Users/Administrator/AppData/Roaming/ssh-forward/config.json",
  version: "0.1.17",
  platform: "win32",
  supportsPasswordAuth: true,
  knownHostsPath: "C:/Users/Administrator/.ssh/ssh_forward_known_hosts",
  config: {
    settings: {
      host_key_policy: "accept_new",
      connect_timeout_seconds: 10,
      server_alive_interval_seconds: 15,
      server_alive_count_max: 3,
      tcp_keep_alive: true,
      compression: false,
    },
    hosts: [makeHost()],
    tunnels,
  },
  statuses: {},
});

/* ------------------------------------------------------------------ */
/* 辅助                                                                */
/* ------------------------------------------------------------------ */

/** 取某条命令最后一次调用的 payload。 */
function payloadOf(command: string): any {
  const calls = invoke.mock.calls.filter((entry) => entry[0] === command);
  if (!calls.length) {
    throw new Error(
      `未观察到对 ${command} 的调用，实际调用：${JSON.stringify(
        invoke.mock.calls.map((entry) => entry[0]),
      )}`,
    );
  }
  return calls[calls.length - 1][1];
}

/**
 * 侧栏主机列表容器。分组开启后服务器名也会出现在**分组头**里（卡片视图与表格视图各一份），
 * 因此按文本或 role 查询主机行时必须限定到侧栏，否则会命中分组头。
 */
function hostList(): HTMLElement {
  const node = document.querySelector(".host-list");
  if (!node) throw new Error("未找到侧栏主机列表 .host-list");
  return node as HTMLElement;
}

/** 渲染 App 并等待首次 get_snapshot 完成。 */
async function renderApp(tunnels: unknown[] = []) {
  invoke.mockImplementation(async (command: string) =>
    command === "get_snapshot" ? makeSnapshot(tunnels) : undefined,
  );
  render(<App />);
  await within(hostList()).findByText(HOST_NAME);
}

/**
 * 隧道列表**同时**渲染卡片视图（`.tunnels-grid`）与表格视图（`.table-wrapper`），
 * 仅靠 `.view-grid` / `.view-table` 这两个 CSS 类切换显隐（styles.css:494-505），
 * 因此两套按钮都在 DOM 里，按 role 查询必须限定到具体视图容器。
 */
function tunnelCardButton(label: string): HTMLElement {
  const container = document.querySelector(".tunnels-grid");
  if (!container) throw new Error("未找到卡片视图容器 .tunnels-grid");
  return within(container as HTMLElement).getByRole("button", { name: label });
}

function tunnelCard(): HTMLElement {
  const container = document.querySelector(".tunnels-grid .tunnel-card");
  if (!container) throw new Error("未找到隧道卡片");
  return container as HTMLElement;
}

function tunnelTable(): HTMLElement {
  const container = document.querySelector(".table-wrapper");
  if (!container) throw new Error("未找到隧道表格");
  return container as HTMLElement;
}

/* ------------------------------------------------------------------ */
/* 测试                                                                */
/* ------------------------------------------------------------------ */

beforeEach(() => {
  // 基础模式 = localStorage 中不存 "ssh-forward-advanced-mode" 的 "true"。
  localStorage.clear();
  invoke.mockReset();
  cleanup();
});

describe("批量转发操作", () => {
  it("读取快照期间取消，不发送任何转发命令", async () => {
    await renderApp([makeRemoteTunnel()]);
    let resolveSnapshot!: (value: ReturnType<typeof makeSnapshot>) => void;
    invoke.mockImplementation(() => new Promise((resolve) => { resolveSnapshot = resolve; }));
    fireEvent.click(screen.getByLabelText("全选"));
    fireEvent.click(screen.getByRole("button", { name: "批量启动" }));
    fireEvent.click(screen.getByRole("button", { name: "取消剩余任务" }));
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? makeSnapshot([makeRemoteTunnel()]) : undefined);
    resolveSnapshot(makeSnapshot([makeRemoteTunnel()]));
    await screen.findByText(/批量操作已取消：成功 0，跳过 0，失败 0，未执行 1/);
    expect(invoke.mock.calls.some(([command]) => command === "start_tunnel")).toBe(false);
  });

  it("失败重试遇到快照异常时保留重试入口", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_snapshot") return makeSnapshot([makeRemoteTunnel()]);
      throw new Error("failed");
    });
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);
    fireEvent.click(screen.getByLabelText("全选"));
    fireEvent.click(screen.getByRole("button", { name: "批量停止" }));
    await screen.findByText(/跳过 1/);
    await waitFor(() => expect((screen.getByRole("button", { name: "批量启动" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "批量启动" }));
    await screen.findByText(/失败 1/);
    await waitFor(() => expect((screen.getByRole("button", { name: "重试失败项（1）" }) as HTMLButtonElement).disabled).toBe(false));
    invoke.mockRejectedValue(new Error("offline"));
    fireEvent.click(screen.getByRole("button", { name: "重试失败项（1）" }));
    await screen.findByText(/批量操作未执行：Error: offline/);
    await waitFor(() => expect((screen.getByRole("button", { name: "重试失败项（1）" }) as HTMLButtonElement).disabled).toBe(false));
    expect(invoke.mock.calls.filter(([command]) => command === "start_tunnel")).toHaveLength(1);
  });

  it("取消等待当前并发批次完成，保留进度且不执行剩余任务", async () => {
    const tunnels = Array.from({ length: 5 }, (_, index) => ({
      ...makeRemoteTunnel(),
      id: index === 0 ? "tunnel-1" : `t-${index + 1}`,
      name: index === 0 ? "expose-web" : `t-${index + 1}`,
    }));
    const resolvers: Array<() => void> = [];
    invoke.mockImplementation((command: string) => command === "get_snapshot"
      ? Promise.resolve(makeSnapshot(tunnels))
      : new Promise<void>((resolve) => { resolvers.push(resolve); }));
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);
    fireEvent.click(screen.getByLabelText("全选"));
    fireEvent.click(screen.getByRole("button", { name: "批量启动" }));
    await screen.findByText(/正在并发启动（进行中 4 项）/);
    expect(screen.getByText("已处理 0/5")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消剩余任务" }));
    expect((screen.getByRole("button", { name: "等待当前操作结束" }) as HTMLButtonElement).disabled).toBe(true);
    resolvers.forEach((finish) => finish());
    await screen.findByText(/批量操作已取消：成功 4，跳过 0，失败 0，未执行 1/);
    expect(screen.getByText("已处理 4/5")).toBeTruthy();
    expect(invoke.mock.calls.filter(([command]) => command === "start_tunnel")).toHaveLength(4);
  });

  it("失败重试独立于当前选择，读取新快照并仅重试原操作失败项", async () => {
    const tunnels = [makeRemoteTunnel(), { ...makeRemoteTunnel(), id: "second", name: "second" }];
    let retry = false;
    invoke.mockImplementation(async (command: string, payload?: { name: string }) => {
      if (command === "get_snapshot") return makeSnapshot(retry
        ? [{ ...tunnels[0], name: "renamed" }, tunnels[1]] : tunnels);
      if (command === "start_tunnel" && payload?.name === "expose-web") throw new Error("busy");
    });
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);
    fireEvent.click(screen.getByLabelText("全选"));
    fireEvent.click(screen.getByRole("button", { name: "批量启动" }));
    await screen.findByText(/成功 1，跳过 0，失败 1/);
    await waitFor(() => expect((screen.getByRole("button", { name: "清空选择" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "清空选择" }));
    retry = true;
    fireEvent.click(screen.getByRole("button", { name: "重试失败项（1）" }));
    await screen.findByText(/成功 1，跳过 0，失败 0/);
    expect(invoke.mock.calls.filter(([command]) => command === "start_tunnel").map(([, payload]) => payload.name)).toEqual(["expose-web", "second", "renamed"]);
    expect(screen.queryByRole("button", { name: /重试失败项/ })).toBeNull();
  });

  it("批量忙碌时保存表单显示原因并保留输入，不误报成功", async () => {
    let finish!: () => void;
    invoke.mockImplementation((command: string) => command === "get_snapshot"
      ? Promise.resolve(makeSnapshot([makeRemoteTunnel()]))
      : new Promise<void>((resolve) => { finish = resolve; }));
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);
    fireEvent.click(screen.getByLabelText("全选"));
    fireEvent.click(screen.getByRole("button", { name: "批量启动" }));
    await screen.findByText("正在启动：expose-web");
    fireEvent.click(within(hostList()).getByRole("button", { name: new RegExp(HOST_NAME) }));
    fireEvent.change(await screen.findByLabelText("SSH 端口"), { target: { value: "2222" } });
    clickSubmit("保存服务器");
    await waitFor(() => expect(screen.getAllByText(/批量任务进行中/).length).toBeGreaterThan(0));
    expect((screen.getByLabelText("SSH 端口") as HTMLInputElement).value).toBe("2222");
    expect(invoke.mock.calls.some(([command]) => command === "edit_host")).toBe(false);
    finish();
    await screen.findByText(/成功 1，跳过 0，失败 0/);
  });

  it("全选后跳过运行和禁用条目，失败后继续执行并汇总", async () => {
    const tunnels = [
      { ...makeRemoteTunnel(), id: "a", name: "running" },
      { ...makeRemoteTunnel(), id: "b", name: "disabled", enabled: false },
      { ...makeRemoteTunnel(), id: "c", name: "bad" },
      { ...makeRemoteTunnel(), id: "d", name: "good" },
    ];
    const snapshot = { ...makeSnapshot(tunnels), statuses: { running: { state: "running" } } };
    invoke.mockImplementation(async (command: string, payload?: { name: string }) => {
      if (command === "get_snapshot") return snapshot;
      if (command === "start_tunnel" && payload?.name === "bad") throw new Error("port busy");
    });
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);
    fireEvent.click(screen.getByLabelText("全选"));
    fireEvent.click(screen.getByRole("button", { name: "批量启动" }));
    await screen.findByText(/成功 1，跳过 2，失败 1/);
    expect(invoke.mock.calls.filter(([command]) => command === "start_tunnel").map(([, payload]) => payload.name)).toEqual(["bad", "good"]);
    expect(screen.getByRole("status").textContent).toContain("port busy");
  });

  it("按服务器选择与跨视图勾选一致，停止只处理选中的活动条目", async () => {
    const tunnels = [makeRemoteTunnel(), { ...makeRemoteTunnel(), id: "other", name: "other", host_id: "host-2" }];
    const snapshot = {
      ...makeSnapshot(tunnels),
      statuses: { "expose-web": { state: "starting" }, other: { state: "running" } },
    };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot : undefined);
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);
    fireEvent.change(screen.getByLabelText("按服务器选择"), { target: { value: "host-1" } });
    expect(screen.getAllByLabelText("选择 expose-web").every((node) => (node as HTMLInputElement).checked)).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "批量停止" }));
    await screen.findByText(/成功 1，跳过 0，失败 0/);
    expect(invoke.mock.calls.filter(([command]) => command === "stop_tunnel").map(([, payload]) => payload.name)).toEqual(["expose-web"]);
  });

  it("执行期间阻止重复提交，快照失败时不发启动命令", async () => {
    await renderApp([makeRemoteTunnel()]);
    fireEvent.click(screen.getByLabelText("全选"));
    let rejectSnapshot!: (reason: Error) => void;
    invoke.mockImplementation((command: string) => command === "get_snapshot"
      ? new Promise((_resolve, reject) => { rejectSnapshot = reject; }) : Promise.resolve());
    const button = screen.getByRole("button", { name: "批量启动" }) as HTMLButtonElement;
    fireEvent.click(button);
    expect(button.disabled).toBe(true);
    fireEvent.click(button);
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? makeSnapshot([makeRemoteTunnel()]) : undefined);
    rejectSnapshot(new Error("offline"));
    await screen.findByText(/批量操作未执行：Error: offline/);
    await waitFor(() => expect(button.disabled).toBe(false));
    expect(invoke.mock.calls.some(([command]) => command === "start_tunnel")).toBe(false);
  });
});

describe("基础模式下的保存语义", () => {
  it("编辑主机时保留未渲染的高级字段（A1 回归）", async () => {
    await renderApp();

    // 进入基础模式：断言高级设置开关确实未开启。
    expect(screen.getByRole("button", { name: /开启高级设置/ })).toBeTruthy();

    fireEvent.click(within(hostList()).getByRole("button", { name: new RegExp(HOST_NAME) }));
    const portInput = (await screen.findByLabelText("SSH 端口")) as HTMLInputElement;
    expect(portInput.value).toBe("22");

    // 用户只改端口，不碰任何高级字段。
    fireEvent.change(portInput, { target: { value: "2222" } });
    clickSubmit("保存服务器");

    await waitFor(() => {
      expect(invoke.mock.calls.some((entry) => entry[0] === "edit_host")).toBe(true);
    });

    const payload = payloadOf("edit_host");
    expect(payload.originalName).toBe(HOST_NAME);
    expect(payload.input.port).toBe(2222);

    // 核心断言：未在表单中渲染的字段必须沿用原值，而不是被写成 null / false。
    expect(payload.input.jumpHostId).toBe("host-jump");
    expect(payload.input.proxyCommand).toBe("nc %h %p");
    expect(payload.input.certificateFile).toBe("/home/deploy/.ssh/id_ed25519-cert.pub");
    expect(payload.input.compression).toBe(true);
    expect(payload.input.customOptions).toEqual(["ServerAliveCountMax=9"]);
    // identities_only 原值为 false，若退化为默认值 true 即说明原值未被沿用。
    expect(payload.input.identitiesOnly).toBe(false);
  });

  it("高级模式下高级字段取自表单而非原值（契约测试）", async () => {
    localStorage.setItem("ssh-forward-advanced-mode", "true");
    await renderApp();

    fireEvent.click(within(hostList()).getByRole("button", { name: new RegExp(HOST_NAME) }));
    const portInput = (await screen.findByLabelText("SSH 端口")) as HTMLInputElement;
    fireEvent.change(portInput, { target: { value: "2222" } });
    clickSubmit("保存服务器");

    await waitFor(() => {
      expect(invoke.mock.calls.some((entry) => entry[0] === "edit_host")).toBe(true);
    });

    // 高级模式下表单由 openHost 用原值预填，因此这些值仍应等于原值——
    // 但若表单被清空，写出的就应是 null。这里同时锁住「预填」与「提交」两端。
    const payload = payloadOf("edit_host");
    expect(payload.input.jumpHostId).toBe("host-jump");
    expect(payload.input.proxyCommand).toBe("nc %h %p");
    expect(payload.input.compression).toBe(true);
    expect(payload.input.customOptions).toEqual(["ServerAliveCountMax=9"]);
  });
});

describe("隧道保存语义", () => {
  it("基础模式下编辑反向转发保留类型与隐藏字段", async () => {
    await renderApp([makeRemoteTunnel()]);

    fireEvent.click(tunnelCardButton("编辑"));
    await screen.findByText("编辑 Tunnel");
    clickSubmit("保存 Tunnel");

    await waitFor(() => {
      expect(invoke.mock.calls.some((entry) => entry[0] === "edit_tunnel")).toBe(true);
    });

    const payload = payloadOf("edit_tunnel");
    expect(payload.originalName).toBe("expose-web");
    expect(payload.input.kind).toBe("remote");
    expect(payload.input.localHost).toBe("127.0.0.1");
    expect(payload.input.remoteHost).toBe("0.0.0.0");
    expect(payload.input.gatewayPorts).toBe(true);
    expect(payload.input.customOptions).toEqual(["ExitOnForwardFailure=yes"]);
    expect(payload.input.autoStart).toBe(false);
    expect(payload.input.autoReconnect).toBe(true);
  });

  it("基础模式下编辑动态隧道不会强制改为 local 或恢复远端字段", async () => {
    const dynamic = {
      ...makeRemoteTunnel(),
      id: "dynamic", name: "proxy", type: "dynamic",
      local: { host: "127.0.0.1", port: 1080 }, remote: undefined,
      gateway_ports: false, custom_options: ["ExitOnForwardFailure=yes"],
    };
    await renderApp([dynamic]);
    fireEvent.click(tunnelCardButton("编辑"));
    clickSubmit("保存 Tunnel");
    await waitFor(() => expect(invoke.mock.calls.some(([command]) => command === "edit_tunnel")).toBe(true));
    const input = payloadOf("edit_tunnel").input;
    expect(input.kind).toBe("dynamic");
    expect(input.remoteHost).toBe(null);
    expect(input.remotePort).toBe(null);
    expect(input.customOptions).toEqual(["ExitOnForwardFailure=yes"]);
  });
});

describe("隧道状态与展示模型", () => {
  it("禁用的 Tunnel 和服务器下的 Tunnel 均不可单项启动", async () => {
    const disabledTunnel = { ...makeRemoteTunnel(), enabled: false };
    await renderApp([disabledTunnel]);
    expect((within(tunnelCard()).getByRole("button", { name: "启动" }) as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    const snapshot = makeSnapshot([makeRemoteTunnel()]);
    snapshot.config.hosts[0].enabled = false;
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot : undefined);
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);
    expect((within(tunnelCard()).getByRole("button", { name: "启动" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("starting 在双视图显示启动中且单项按钮不可再次启动", async () => {
    const snapshot = { ...makeSnapshot([makeRemoteTunnel()]), statuses: { "expose-web": { state: "starting" } } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot : undefined);
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);

    expect(tunnelCard().querySelector(".status")?.textContent).toBe("启动中");
    expect(tunnelTable().querySelector(".status")?.textContent).toBe("启动中");
    const buttons = [
      within(tunnelCard()).getByRole("button", { name: "启动中" }),
      within(tunnelTable()).getByRole("button", { name: "启动中" }),
    ] as HTMLButtonElement[];
    expect(buttons.every((button) => button.disabled)).toBe(true);
    fireEvent.click(buttons[0]);
    expect(invoke.mock.calls.some(([command]) => command === "start_tunnel")).toBe(false);
  });

  it("reconnecting 显示重连等待且按钮允许停止取消", async () => {
    const snapshot = { ...makeSnapshot([makeRemoteTunnel()]), statuses: {
      "expose-web": { state: "reconnecting", message: "network down\n约 2 秒后重试" },
    } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot : undefined);
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);

    expect(tunnelCard().querySelector(".status")?.textContent).toBe("重连等待");
    const button = within(tunnelCard()).getByRole("button", { name: "取消重连" });
    expect((button as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(button);
    await waitFor(() => expect(invoke.mock.calls.some(([command]) => command === "stop_tunnel")).toBe(true));
  });

  it("paused 在双视图显示手动重试且批量启动不会跳过", async () => {
    const snapshot = { ...makeSnapshot([makeRemoteTunnel()]), statuses: {
      "expose-web": { state: "paused", message: "自动重连已暂停：连续失败 8 次。\n请手动重试。" },
    } };
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot : undefined);
    render(<App />);
    await within(hostList()).findByText(HOST_NAME);

    expect(tunnelCard().querySelector(".status")?.textContent).toBe("重连已暂停");
    expect(tunnelTable().querySelector(".status")?.textContent).toBe("重连已暂停");
    fireEvent.click(within(tunnelCard()).getByRole("button", { name: "手动重试" }));
    await waitFor(() => expect(invoke.mock.calls.filter(([command]) => command === "start_tunnel")).toHaveLength(1));

    fireEvent.click(screen.getByLabelText("全选"));
    fireEvent.click(screen.getByRole("button", { name: "批量启动" }));
    await waitFor(() => expect(invoke.mock.calls.filter(([command]) => command === "start_tunnel")).toHaveLength(2));
    expect(screen.getByText(/成功 1，跳过 0，失败 0/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "批量停止" }));
    await waitFor(() => expect(invoke.mock.calls.filter(([command]) => command === "stop_tunnel")).toHaveLength(1));
  });

  it("Remote 在卡片和表格统一显示远端绑定到本地目标且不称公网", async () => {
    await renderApp([makeRemoteTunnel()]);
    for (const view of [tunnelCard(), tunnelTable()]) {
      expect(view.textContent).toContain("远端绑定");
      expect(view.textContent).toContain("0.0.0.0:8080");
      expect(view.textContent).toContain("本地目标");
      expect(view.textContent).toContain("127.0.0.1:3000");
      expect(view.textContent).not.toContain("公网");
    }
  });
});

describe("GatewayPorts 表单行为", () => {
  it("Local 勾选 GatewayPorts 不改写本地监听地址", async () => {
    localStorage.setItem("ssh-forward-advanced-mode", "true");
    const local = { ...makeRemoteTunnel(), type: "local", gateway_ports: false,
      local: { host: "127.0.0.1", port: 3000 }, remote: { host: "db.internal", port: 5432 } };
    await renderApp([local]);
    fireEvent.click(tunnelCardButton("编辑"));
    const address = screen.getByLabelText("本地监听地址") as HTMLSelectElement;
    expect(address.value).toBe("127.0.0.1");
    fireEvent.click(screen.getByLabelText(/开启网关端口转发/));
    expect(address.value).toBe("127.0.0.1");
  });

  it("Remote 隐藏本地 GatewayPorts 控件并提示服务端 sshd 依赖", async () => {
    localStorage.setItem("ssh-forward-advanced-mode", "true");
    await renderApp([makeRemoteTunnel()]);
    fireEvent.click(tunnelCardButton("编辑"));
    expect(screen.queryByLabelText(/开启网关端口转发/)).toBeNull();
    expect(screen.getByText(/需要服务端/).textContent).toContain("GatewayPorts");
    expect(screen.queryByRole("button", { name: "随机" })).toBeNull();
    const target = screen.getByLabelText("本地目标地址") as HTMLInputElement;
    expect(target.value).toBe("127.0.0.1");
    fireEvent.change(target, { target: { value: "192.168.1.20" } });
    clickSubmit("保存 Tunnel");
    await waitFor(() => expect(payloadOf("edit_tunnel").input.localHost).toBe("192.168.1.20"));
  });
});
