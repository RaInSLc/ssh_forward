import { beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "./App";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));

const host = { id: "host-1", name: "server", hostname: "example.test", port: 22,
  username: "user", auth: { type: "password", encrypted_password: "cipher" }, enabled: true };
const snapshot = () => ({ path: "C:/app/config.json", version: "0.1.23", platform: "windows",
  supportsPasswordAuth: true, knownHostsPath: "C:/app/known_hosts", supervisor: { state: "running" },
  scheduler: { active: 0, pending: 0, limit: 4 }, config: { settings: {
    host_key_policy: "accept_new", connect_timeout_seconds: 10, server_alive_interval_seconds: 15,
    server_alive_count_max: 3, tcp_keep_alive: true, compression: false }, hosts: [host], tunnels: [] }, statuses: {} });

beforeEach(() => { cleanup(); localStorage.clear(); invoke.mockReset(); });

async function openWizard() {
  render(<App />);
  const list = document.querySelector(".host-list") as HTMLElement;
  await within(list).findByText("server");
  fireEvent.click(within(list).getByRole("button", { name: /server/ }));
  fireEvent.click(screen.getByRole("button", { name: "配置密钥登录" }));
  return screen.getByRole("dialog", { name: "配置 SSH 密钥登录" });
}

describe("SSH 密钥登录向导", () => {
  it("可选高级字段为空时不会阻止保存服务器", async () => {
    localStorage.setItem("ssh-forward-advanced-mode", "true");
    invoke.mockImplementation(async (command: string) => command === "get_snapshot" ? snapshot() : undefined);
    render(<App />);
    const list = document.querySelector(".host-list") as HTMLElement;
    fireEvent.click(await within(list).findByRole("button", { name: /server/ }));
    fireEvent.click(screen.getByRole("button", { name: /高级设置（/ }));
    expect((screen.getByLabelText(/ProxyCommand，可选/) as HTMLInputElement).required).toBe(false);
    expect((screen.getByLabelText(/CertificateFile，可选/) as HTMLInputElement).required).toBe(false);
    expect(screen.getByRole("button", { name: "保存服务器" }).closest("form")!.checkValidity()).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "保存服务器" }));
    await waitFor(() => expect(invoke.mock.calls.some(([command]) => command === "edit_host")).toBe(true));
  });

  it("忙碌时关闭显示原因且不丢弃请求，完成后可继续并正常关闭", async () => {
    let finish!: (value: unknown) => void;
    invoke.mockImplementation((command: string) => command === "get_snapshot"
      ? Promise.resolve(snapshot()) : new Promise((resolve) => { finish = resolve; }));
    const dialog = await openWizard();
    fireEvent.click(within(dialog).getByRole("button", { name: "检查并继续" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭" }));
    expect(within(dialog).getByText("操作正在进行，请等待完成后关闭。")).toBeTruthy();
    finish({ sshVersion: "OpenSSH", keygenAvailable: true });
    await within(dialog).findByText("第 2 步：选择或生成密钥");
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("完成检查、生成、部署、验证，并在明确删除密码后切换认证", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_snapshot") return snapshot();
      if (command === "check_ssh_key_tools") return { sshVersion: "OpenSSH_9.9", keygenAvailable: true };
      if (command === "prepare_ssh_key") return { privateKeyPath: "C:/keys/id_ed25519", keyType: "ssh-ed25519", fingerprint: "SHA256:key" };
      if (command === "deploy_host_public_key") return { disposition: "inserted", fingerprint: "SHA256:key" };
      if (command === "verify_host_private_key" || command === "commit_host_private_key") {
        return { privateKeyPath: "C:/keys/id_ed25519", keyType: "ssh-ed25519", fingerprint: "SHA256:key" };
      }
      return undefined;
    });
    const dialog = await openWizard();
    fireEvent.click(within(dialog).getByRole("button", { name: "检查并继续" }));
    await within(dialog).findByText("OpenSSH 工具检查通过");
    fireEvent.click(within(dialog).getByLabelText("生成新的 Ed25519 密钥"));
    fireEvent.change(within(dialog).getByLabelText("私钥路径"), { target: { value: "C:/keys/id_ed25519" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "准备密钥" }));
    await within(dialog).findByText("Ed25519 密钥已生成");
    fireEvent.click(within(dialog).getByRole("button", { name: "部署公钥" }));
    await within(dialog).findByText("公钥已部署");
    fireEvent.click(within(dialog).getByRole("button", { name: "验证登录" }));
    await within(dialog).findByText("独立私钥登录验证成功");
    fireEvent.click(within(dialog).getByLabelText(/删除本地保存的加密密码/));
    fireEvent.click(within(dialog).getByRole("button", { name: "切换为私钥认证" }));
    await waitFor(() => expect(invoke.mock.calls.some(([command, payload]) =>
      command === "commit_host_private_key" && payload.removeStoredPassword === true)).toBe(true));
  });

  it("默认保留密码时不调用本地认证切换命令", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_snapshot") return snapshot();
      if (command === "check_ssh_key_tools") return { sshVersion: "OpenSSH", keygenAvailable: true };
      if (command === "prepare_ssh_key" || command === "verify_host_private_key") return {
        privateKeyPath: "C:/keys/id", keyType: "ssh-ed25519", fingerprint: "SHA256:key" };
      if (command === "deploy_host_public_key") return { disposition: "already_present", fingerprint: "SHA256:key" };
      return undefined;
    });
    const dialog = await openWizard();
    for (const button of ["检查并继续", "准备密钥", "部署公钥", "验证登录"]) {
      if (button === "准备密钥") fireEvent.change(within(dialog).getByLabelText("私钥路径"), { target: { value: "C:/keys/id" } });
      fireEvent.click(await within(dialog).findByRole("button", { name: button }));
      await waitFor(() => expect(within(dialog).queryByRole("button", { name: button })).toBeNull());
    }
    fireEvent.click(within(dialog).getByRole("button", { name: "保留密码并完成" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "配置 SSH 密钥登录" })).toBeNull());
    expect(invoke.mock.calls.some(([command]) => command === "commit_host_private_key")).toBe(false);
  });
});
