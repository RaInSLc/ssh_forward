import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { newTunnel } from "../../appDefaults";
import { TunnelFormModal } from "./TunnelFormModal";

afterEach(cleanup);

function setup(overrides: Partial<ReturnType<typeof newTunnel>> = {}) {
  const save = vi.fn((event) => event.preventDefault());
  const remove = vi.fn().mockResolvedValue(undefined);
  const randomPort = vi.fn().mockResolvedValue(undefined);
  const close = vi.fn();
  render(<TunnelFormModal editing="web" form={{ ...newTunnel(), name: "web", hostName: "server", ...overrides }}
    setForm={vi.fn()} hosts={[{ id: "h", name: "server", hostname: "example.test", username: "user",
      port: 22, enabled: true, auth: { type: "ssh_agent" } }]} advancedMode showAdvanced
    setShowAdvanced={vi.fn()} error="" close={close} save={save} remove={remove} randomPort={randomPort} />);
  return { save, remove, randomPort, close, name: screen.getByLabelText("名称 (用于标记区分)") };
}

describe("Tunnel confirmation actions", () => {
  it("shows explicit confirmation and cancellation buttons and confirms by click", () => {
    const { save, close } = setup();
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    expect(save).toHaveBeenCalledTimes(1);
    expect(close).not.toHaveBeenCalled();
  });

  it("cancels without submitting or deleting", () => {
    const { save, close, remove } = setup();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(close).toHaveBeenCalledTimes(1);
    expect(save).not.toHaveBeenCalled();
    expect(remove).not.toHaveBeenCalled();
  });

  it("also supports Enter as a secondary save action", () => {
    const { save, name } = setup();
    fireEvent.keyDown(name, { key: "Enter" });
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("preserves browser validation for invalid required fields and ports", () => {
    const { save, name } = setup();
    (name as HTMLInputElement).value = "";
    fireEvent.keyDown(name, { key: "Enter" });
    expect(save).not.toHaveBeenCalled();
    (name as HTMLInputElement).value = "web";
    const port = screen.getByLabelText("本地监听端口") as HTMLInputElement;
    port.value = "0";
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    fireEvent.keyDown(port, { key: "Enter" });
    expect(save).not.toHaveBeenCalled();
  });

  it("does not save on IME confirmation, held keys, modifiers or multiline input", () => {
    const { save, name } = setup();
    for (const extra of [{ isComposing: true }, { keyCode: 229 }, { repeat: true },
      { ctrlKey: true }, { shiftKey: true }, { altKey: true }, { metaKey: true }]) {
      fireEvent.keyDown(name, { key: "Enter", ...extra });
    }
    fireEvent.keyDown(screen.getByRole("textbox", { name: /自定义 OpenSSH/ }), { key: "Enter" });
    fireEvent.keyDown(screen.getByLabelText("应用启动时自动启动"), { key: "Enter" });
    fireEvent.keyDown(screen.getByLabelText("连接目标服务器"), { key: "Enter" });
    expect(save).not.toHaveBeenCalled();
  });

  it("shows the local browser url preview with the configured security code", () => {
    setup({ localPort: 12395, browserPath: "http://127.0.0.1:37938/0bf9b742cb" });
    expect(screen.getByText("http://127.0.0.1:12395/0bf9b742cb")).toBeTruthy();
  });

  it("does not report a valid browser path as invalid on non-loopback hosts", () => {
    setup({ localHost: "0.0.0.0", localPort: 12395, browserPath: "/0bf9b742cb" });
    expect(screen.getByText(/暂不支持用浏览器打开/)).toBeTruthy();
    expect(screen.queryByText(/访问路径格式无效/)).toBeNull();
  });

  it("keeps random port, deletion and Escape separate from saving", () => {
    const { save, randomPort, remove, close } = setup();
    fireEvent.click(screen.getByRole("button", { name: "随机" }));
    fireEvent.click(screen.getByRole("button", { name: "删除 Tunnel" }));
    fireEvent.keyDown(document, { key: "Escape" });
    expect(randomPort).toHaveBeenCalledTimes(1);
    expect(remove).toHaveBeenCalledWith("web");
    expect(close).toHaveBeenCalledTimes(1);
    expect(save).not.toHaveBeenCalled();
  });
});
