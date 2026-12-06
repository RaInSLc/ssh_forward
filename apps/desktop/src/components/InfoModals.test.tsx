import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { Update } from "@tauri-apps/plugin-updater";
import { AboutModal } from "./InfoModals";

afterEach(cleanup);

describe("AboutModal 更新与一键重启交互", () => {
  it("更新安装完成后展示立即重启应用按钮并触发重启回调", () => {
    const checkUpdate = vi.fn().mockResolvedValue(undefined);
    const install = vi.fn().mockResolvedValue(undefined);
    const restart = vi.fn().mockResolvedValue(undefined);
    const fakeUpdate = { version: "0.1.31", body: "修复并优化" } as unknown as Update;

    render(
      <AboutModal
        version="0.1.30"
        update={fakeUpdate}
        checking={false}
        progress={100}
        downloaded={true}
        message="更新已安装完成，点击下方按钮立即重启生效。"
        close={vi.fn()}
        checkUpdate={checkUpdate}
        install={install}
        restart={restart}
      />,
    );

    const button = screen.getByRole("button", { name: "立即重启应用" });
    fireEvent.click(button);
    expect(restart).toHaveBeenCalledTimes(1);
    expect(checkUpdate).not.toHaveBeenCalled();
    expect(install).not.toHaveBeenCalled();
  });
});

