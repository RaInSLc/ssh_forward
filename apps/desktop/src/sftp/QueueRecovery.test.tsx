import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { SftpWorkspace } from "./SftpWorkspace";
import type { Entry, Listing, Progress, Request, Target } from "./model";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const host: Target = {
  id: "b", name: "B", address: "guest@b.example.test:22", jump: "A",
  expectedPath: "fixture/config.json", expectedGeneration: 5,
};
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const click = (name: string) => fireEvent.click(button(name));
const interrupted = {
  code: "uncertain", message: "保存结果待核对", receipt: "proof", temporary: ".ssh-forward-t.part",
};
const done = (r: Request): Progress => ({
  id: r.id, bytes: r.size ?? 0, total: r.size ?? 0, finished: 1, items: 1, scanning: false,
});
const file = (name: string, stamp?: string): Entry => ({
  name, kind: "file", size: 1048595, modified: 1773100000, stamp,
});
const changePath = (side: string, path: string) => {
  const field = screen.getByLabelText(side + "路径");
  fireEvent.change(field, { target: { value: path } });
  fireEvent.submit(field.closest("form")!);
};

function fixture() {
  const local: Listing = {
    path: "D:\\folder", parent: "D:\\", roots: ["D:\\"],
    entries: [file("one", "1773100000000000011"), file("two", "1773100000000000012"),
      { name: "tree", kind: "folder", modified: 1773100000, size: null }],
  };
  const remote: Listing = { path: "/dest", parent: "/", roots: [], entries: [file("data")] };
  const back = vi.fn();
  const transfer = vi.fn().mockImplementation(async (r) => done(r));
  const check = vi.fn().mockImplementation(async (r) => done(r));
  const status = vi.fn().mockResolvedValue({ connected: true, progress: null });
  const list = vi.fn().mockImplementation(async (args) => {
    if (args.path === "/blocked") throw new Error("路径不可读");
    const dir = args.remote ? remote : local;
    return { ...dir, path: args.path ?? dir.path };
  });
  let count = 0;
  invoke.mockImplementation(async (name, args) => {
    switch (name) {
      case "sftp_begin": return "session-" + (++count);
      case "sftp_connect": return remote;
      case "sftp_list": return list(args);
      case "sftp_transfer": return transfer(args.transfer);
      case "sftp_check_transfer": return check(args.transfer);
      case "sftp_status": return status();
      case "sftp_cancel": return true;
    }
  });
  async function send(upload: boolean, ...selected: string[]) {
    render(<StrictMode>
      <SftpWorkspace target={host} dark={false} stale={false} toggleTheme={vi.fn()} back={back} />
    </StrictMode>);
    await screen.findByText("已连接");
    await screen.findByText("one");
    for (const name of selected) fireEvent.click(screen.getByLabelText("选择 " + name));
    click(upload ? "上传" : "下载");
    await waitFor(() => expect(transfer).toHaveBeenCalledTimes(1));
  }
  return { local, remote, back, transfer, check, list, status, send };
}

beforeEach(() => { invoke.mockReset(); });
afterEach(cleanup);

describe("SFTP 断线核对与恢复", () => {
  it("本地源父目录消失仍可只读核对，核对成功与临时项清理分开记录", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ ...interrupted, disconnected: true });
    app.check.mockImplementationOnce(async (r) => ({ ...done(r), temporary: interrupted.temporary }));
    await app.send(true, "one");
    await screen.findByRole("button", { name: "重新连接" });
    app.list.mockRejectedValueOnce(new Error("原目录已移动"));
    click("重新连接");
    await screen.findByText(/原目录已移动/);
    await waitFor(() => expect(button("核对目标 one").disabled).toBe(false));
    expect(button("上传").disabled).toBe(true);
    app.list.mockResolvedValueOnce({ ...app.remote, entries: [file("one"), file(interrupted.temporary)] });
    click("核对目标 one");
    await screen.findByText(/目标已核对/);
    expect(invoke).toHaveBeenCalledWith("sftp_check_transfer", {
      sessionId: "session-2", receipt: interrupted.receipt, temporary: interrupted.temporary,
      transfer: expect.objectContaining({ localDir: app.local.path, remoteDir: app.remote.path }),
    });
    expect(app.transfer).toHaveBeenCalledTimes(1);
    click("清除记录");
    expect(screen.getByText(/临时项目清理未确认/).textContent).toContain("/dest/.ssh-forward-t.part");
    expect(screen.getByText(/原目录已移动/)).toBeTruthy();
    click("返回");
    expect(app.back).toHaveBeenCalledWith(expect.stringContaining("/dest/.ssh-forward-t.part"));
  });

  it("下载后核对本地目标，源侧导航失败不会解除或阻止核对", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ ...interrupted, temporary: null });
    await app.send(false, "data");
    await screen.findByText(/结果待核对/);
    changePath("远程", "/blocked");
    await screen.findByText(/路径不可读/);
    click("返回");
    expect(screen.getByRole("dialog").textContent).toContain("D:\\folder\\data");
    click("留在此页");
    await waitFor(() => expect(button("核对目标 data").disabled).toBe(false));
    app.list.mockResolvedValueOnce({ ...app.local, entries: [file("data")] });
    click("核对目标 data");
    await screen.findByText(/目标已核对/);
    expect(invoke).toHaveBeenCalledWith("sftp_check_transfer", expect.objectContaining({
      temporary: null, receipt: interrupted.receipt,
      transfer: expect.objectContaining({ upload: false, remoteDir: "/dest", localDir: app.local.path }),
    }));
    expect(app.transfer).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/临时项目清理未确认/)).toBeNull();
    expect(screen.getByRole("alert").textContent).toContain("路径不可读");
  });

  it("离开原目标路径后先确认只读核对，取消后回到原路径仍可单击核对", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce(interrupted);
    await app.send(true, "one");
    await screen.findByText(/结果待核对/);
    await waitFor(() => expect(button("核对目标 one").disabled).toBe(false));
    changePath("远程", "/other");
    const remotePath = screen.getByLabelText("远程路径") as HTMLInputElement;
    await waitFor(() => expect(remotePath.value).toBe("/other"));
    click("核对目标 one");
    const dialog = screen.getByRole("dialog", { name: "核对原目标" });
    expect(dialog.textContent).toContain("/dest/one");
    expect(dialog.textContent).not.toContain("/other/one");
    click("取消");
    expect(app.check).not.toHaveBeenCalled();
    changePath("远程", "/dest");
    await waitFor(() => expect(remotePath.value).toBe("/dest"));
    app.list.mockResolvedValueOnce({ ...app.remote, entries: [file("one")] });
    click("核对目标 one");
    await screen.findByText(/目标已核对/);
    expect(app.check).toHaveBeenCalledTimes(1);
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });

  it("有待核对和暂停项时离页前告知数量和路径，允许放弃未开始项", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ ...interrupted, disconnected: true });
    await app.send(true, "one", "two");
    await screen.findByRole("button", { name: "放弃 two" });
    click("返回");
    const text = screen.getByRole("dialog").textContent;
    expect(text).toContain("待核对 1 项，待恢复 1 项");
    expect(text).toContain("/dest/two");
    expect(text).toContain("/dest/one");
    expect(app.back).not.toHaveBeenCalled();
    click("留在此页");
    click("放弃 two");
    expect(screen.queryByRole("button", { name: "恢复 two" })).toBeNull();
    expect(button("核对目标 one").disabled).toBe(true);
    click("返回");
    click("确认离开");
    expect(app.back).toHaveBeenCalledTimes(1);
    expect(app.back.mock.calls[0][0]).toContain("/dest/.ssh-forward-t.part");
    expect(app.back.mock.calls[0][0]).not.toContain("/dest/two");
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });

  it("高精度时间和大小未变也要确认后才恢复本地文件", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ code: "failed", message: "断线", disconnected: true });
    await app.send(true, "one", "two");
    await screen.findByRole("button", { name: "重新连接" });
    click("重新连接");
    await waitFor(() => expect(button("恢复 two").disabled).toBe(false));
    expect(app.transfer).toHaveBeenCalledTimes(1);
    click("恢复 two");
    expect(screen.getByRole("dialog").textContent).toContain("无法确认内容");
    expect(app.transfer).toHaveBeenCalledTimes(1);
    click("确认传输当前版本");
    await screen.findByText(/已校验/);
    expect(app.transfer.mock.calls[1][0].name).toBe("two");
  });

  it.each([
    [true, "tree", "子项"],
    [false, "data", "无法确认内容"],
  ] as const)("失败后无法证明 %s %s 的版本一致时先确认", async (upload, name, reason) => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ code: "failed", message: "权限不足" });
    await app.send(upload, name);
    await screen.findByText("权限不足");
    click("重试 " + name);
    const text = screen.getByRole("dialog").textContent;
    expect(text).toContain(reason);
    expect(text).toContain(app.local.path);
    expect(text).toContain(app.remote.path);
    if (!upload) expect(text).toContain("1048595 字节");
    click("取消");
    expect(app.transfer).toHaveBeenCalledTimes(1);
    click("重试 " + name);
    click("确认传输当前版本");
    await screen.findByText(/已校验/);
    expect(app.transfer).toHaveBeenCalledTimes(2);
  });

  it("精确时间有微小变化时显示新旧纳秒值", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ code: "failed", message: "权限不足" });
    await app.send(true, "one");
    await screen.findByText("权限不足");
    app.local.entries = [file("one", "1773100000000000013")];
    click("本地刷新");
    await waitFor(() => expect(screen.queryByText("two")).toBeNull());
    click("重试 one");
    const text = screen.getByRole("dialog").textContent;
    expect(text).toContain(".000000011");
    expect(text).toContain(".000000013");
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });

  it("请求取消后出现不确定回执，离页前再次确认", async () => {
    const app = fixture();
    let fail!: (err: unknown) => void;
    app.transfer.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
    await app.send(true, "one");
    click("返回");
    click("取消传输并返回");
    await act(async () => fail({ ...interrupted, disconnected: true }));
    await screen.findByRole("button", { name: "确认离开" });
    expect(app.back).not.toHaveBeenCalled();
    click("留在此页");
    expect(button("核对目标 one").disabled).toBe(true);
  });

  it.each(["publishing", "finalizing"] as const)("阶段 %s 仅允许取消后续条目", async (phase) => {
    const app = fixture();
    let finish!: () => void;
    app.transfer.mockImplementationOnce((r) => new Promise((resolve) => {
      app.status.mockResolvedValue({ connected: true, progress: { ...done(r), phase } });
      finish = () => resolve(done(r));
    }));
    await app.send(true, "one", "two");
    await screen.findByRole("button", { name: "取消后续任务" });
    expect(button("取消 one").disabled).toBe(true);
    click("取消后续任务");
    expect(screen.getByText("已取消")).toBeTruthy();
    expect(invoke.mock.calls.some(([name]) => name === "sftp_cancel")).toBe(false);
    await act(async () => finish());
    await screen.findByText(/已校验/);
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });
});

describe("断线前明确未开始的任务", () => {
  const unavailable = { code: "not_started", disconnected: true, message: "会话已关闭" };

  it.each([2, 3])("%i 项之间断线，保留当前项和后续项，重连后逐项确认恢复", async (count) => {
    const app = fixture();
    let finish!: () => void;
    app.transfer.mockImplementationOnce((r) => new Promise((resolve) => { finish = () => resolve(done(r)); }))
      .mockRejectedValueOnce(unavailable);
    const names = count === 2 ? ["one", "two"] : ["tree", "one", "two"];
    await app.send(true, ...names);
    await act(async () => finish());
    await screen.findByRole("button", { name: "重新连接" });
    const second = app.transfer.mock.calls[1][0] as Request;
    expect(second.name).toBe(names[1]);
    expect(screen.getAllByText("待恢复 · 尚未开始")).toHaveLength(count - 1);
    click("清除记录");
    expect(screen.getAllByText("待恢复 · 尚未开始")).toHaveLength(count - 1);
    click("返回");
    const prompt = screen.getByRole("dialog").textContent;
    expect(prompt).toContain("待恢复 " + (count - 1) + " 项");
    for (const name of names.slice(1)) expect(prompt).toContain("/dest/" + name);
    expect(app.back).not.toHaveBeenCalled();
    click("留在此页");
    click("重新连接");
    await waitFor(() => expect(button("恢复 " + second.name).disabled).toBe(false));
    expect(app.transfer).toHaveBeenCalledTimes(2);
    click("恢复 " + second.name);
    expect(screen.getByRole("dialog").textContent).toContain("/dest/" + second.name);
    expect(app.transfer).toHaveBeenCalledTimes(2);
    click("确认传输当前版本");
    await screen.findByText(/已校验/);
    expect(app.transfer).toHaveBeenCalledTimes(3);
    expect(app.transfer.mock.calls[2][0]).toMatchObject({ name: second.name, remoteDir: "/dest" });
    expect(app.transfer.mock.calls[2][0].id).not.toBe(second.id);
    expect(screen.queryAllByText("待恢复 · 尚未开始")).toHaveLength(count - 2);
  });

  it.each([
    { ...unavailable, code: "failed" },
    { ...unavailable, disconnected: false },
    { ...unavailable, temporary: ".ssh-forward-a.part" },
  ])("不从普通断线、非断线或有残留的结果推断未开始 %j", async (reason) => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce(reason);
    await app.send(true, "one");
    await screen.findByRole("button", { name: "重试 one" });
    expect(screen.queryByText("待恢复 · 尚未开始")).toBeNull();
  });

  it("核对尚未开始就断开仍使用原回执核对", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce(interrupted);
    app.check.mockRejectedValueOnce(unavailable);
    await app.send(true, "one");
    await screen.findByText(/结果待核对/);
    await waitFor(() => expect(button("远程刷新").disabled).toBe(false));
    click("核对目标 one");
    fireEvent.click(await screen.findByRole("button", { name: "重新连接" }));
    await waitFor(() => expect(button("核对目标 one").disabled).toBe(false));
    expect(screen.queryByText("待恢复 · 尚未开始")).toBeNull();
    app.list.mockResolvedValueOnce({ ...app.remote, entries: [file("one")] });
    click("核对目标 one");
    await screen.findByText(/目标已核对/);
    expect(app.transfer).toHaveBeenCalledTimes(1);
    expect(app.check).toHaveBeenCalledTimes(2);
    expect(invoke).toHaveBeenCalledWith("sftp_check_transfer", expect.objectContaining({
      sessionId: "session-2", receipt: interrupted.receipt, temporary: interrupted.temporary,
    }));
  });
});

describe("残留临时项与目录刷新", () => {
  const temporary = ".ssh-forward-example.part";
  const reason = { code: "failed", message: "传输失败", temporary };

  it.each([
    [true, "cancelled"], [true, "failed"], [false, "cancelled"], [false, "failed"],
  ] as const)("上传=%s 终态=%s 后刷新原目录，关闭提示仍可查看路径", async (upload, code) => {
    const app = fixture();
    const dest = upload ? app.remote : app.local;
    const full = dest.path + (upload ? "/" : "\\") + temporary;
    app.list.mockImplementation(async (q) => {
      if (q.path === dest.path) return { ...dest, entries: [...dest.entries, file(temporary)] };
      return q.remote ? app.remote : app.local;
    });
    app.transfer.mockRejectedValueOnce({ ...reason, code });
    await app.send(upload, upload ? "one" : "data");
    await screen.findByText("临时项 · 列表中可见");
    const refresh = app.list.mock.calls.filter(([q]) => q.path === dest.path);
    expect(refresh).toEqual([[{ sessionId: upload ? "session-1" : null, remote: upload, path: dest.path }]]);
    click("确认已知清理提示");
    expect(screen.queryByText(/临时项目清理未确认/)).toBeNull();
    expect(screen.getByText(full)).toBeTruthy();
    click("隐藏项");
    expect(screen.getByRole("option", { name: temporary })).toBeTruthy();
    app.list.mockResolvedValueOnce(dest);
    click(upload ? "远程刷新" : "本地刷新");
    await screen.findByText("临时项 · 列表中未见");
    expect(screen.getByText(full)).toBeTruthy();
    click("清除记录");
    click("返回");
    expect(app.back).toHaveBeenCalledWith(expect.stringContaining(full));
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });

  it("断开时下载残留仅用离线本地读取刷新", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ ...reason, disconnected: true });
    await app.send(false, "data");
    await screen.findByRole("button", { name: "重新连接" });
    await waitFor(() => expect(app.list).toHaveBeenCalledWith({
      sessionId: null, remote: false, path: app.local.path,
    }));
    expect(app.list).toHaveBeenCalledTimes(2);
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });

  it("断线上传保留原路径，重连返回其他目录不刷新错误位置", async () => {
    const app = fixture();
    app.transfer.mockRejectedValueOnce({ ...reason, disconnected: true });
    await app.send(true, "one");
    await screen.findByRole("button", { name: "重新连接" });
    click("确认已知清理提示");
    expect(screen.getByText("可能的临时项")).toBeTruthy();
    app.remote.path = "/elsewhere";
    click("重新连接");
    await screen.findByText("已连接");
    expect(screen.getByText("/dest/" + temporary)).toBeTruthy();
    expect(app.list.mock.calls.some(([q]) => q.remote)).toBe(false);
    changePath("远程", "/dest");
    await screen.findByText("临时项 · 列表中未见");
    expect(app.list.mock.calls.filter(([q]) => q.remote)).toEqual([
      [{ sessionId: "session-2", remote: true, path: "/dest" }],
    ]);
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });
});
