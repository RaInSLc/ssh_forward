import { beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "./App";
import { clickSubmit } from "./testFormActions";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));

const HOST_NAME = "prod-bastion";

const makeRemoteTunnel = () => ({
  id: "tunnel-remote",
  name: "expose-web",
  host_id: "host-1",
  type: "remote",
  local: { host: "127.0.0.1", port: 3000 },
  remote: { host: "0.0.0.0", port: 8080 },
  gateway_ports: true,
  custom_options: ["AddressFamily=inet"],
  auto_open_browser: false,
  auto_start: false,
  auto_reconnect: true,
  enabled: true,
});

const makeSnapshot = (tunnels: unknown[]) => ({
  path: "C:/Users/Administrator/AppData/Roaming/ssh-forward/config.json",
  version: "0.1.31",
  platform: "windows",
  supportsPasswordAuth: true,
  config: {
    settings: {
      host_key_policy: "accept_new",
      connect_timeout_seconds: 10,
      server_alive_interval_seconds: 15,
      server_alive_count_max: 3,
      tcp_keep_alive: true,
      compression: false,
    },
    hosts: [{
      id: "host-1",
      name: HOST_NAME,
      hostname: "10.0.0.5",
      port: 22,
      username: "deploy",
      auth: { type: "ssh_agent" },
      enabled: true,
    }],
    tunnels,
  },
  statuses: {},
  supervisor: { state: "running" },
});

async function renderApp(tunnels: unknown[]) {
  invoke.mockImplementation(async (command: string) =>
    command === "get_snapshot" ? makeSnapshot(tunnels) : undefined,
  );
  render(<App />);
  const hostList = document.querySelector(".host-list") as HTMLElement;
  await within(hostList).findByText(HOST_NAME);
}

function tunnelCardButton(name: string): HTMLElement {
  const card = document.querySelector(".tunnels-grid .tunnel-card") as HTMLElement;
  return within(card).getByRole("button", { name });
}

function payloadOf(command: string) {
  const call = invoke.mock.calls.find((entry) => entry[0] === command);
  if (!call) throw new Error(`未找到 ${command} 调用`);
  return call[1];
}

beforeEach(() => {
  localStorage.clear();
  invoke.mockReset();
  cleanup();
});

describe("GatewayPorts 表单行为", () => {
  it("Local 勾选 GatewayPorts 不改写本地监听地址", async () => {
    localStorage.setItem("ssh-forward-advanced-mode", "true");
    const local = {
      ...makeRemoteTunnel(),
      type: "local",
      gateway_ports: false,
      local: { host: "127.0.0.1", port: 3000 },
      remote: { host: "db.internal", port: 5432 },
    };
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

