import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { SftpWorkspace } from "./SftpWorkspace";
import type { Entry, Listing, Request, Target } from "./model";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const target: Target = {
  id: "host", expectedGeneration: 8, expectedPath: "fixture/config.json",
  name: "测试主机", address: "guest@host.example.test:22",
};
const part = ".ssh-forward-fixture.part";
const file: Entry = { kind: "file", name: "report", size: 8, modified: 1773100000 };
const missing = { code: "missing", message: "未找到最终目标" };
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const click = (name: string) => fireEvent.click(button(name));
const success = (r: Request) => ({
  id: r.id, bytes: r.size, total: r.size, items: 1, finished: 1, scanning: false,
});
const first = "核对目标 report";
const again = "再次核对 report";
const resend = "重新传输当前版本 report";
const approve = "确认传输当前版本";

function navigate(side: string, path: string) {
  const input = screen.getByLabelText(side + "路径") as HTMLInputElement;
  fireEvent.change(input, { target: { value: path } });
  fireEvent.submit(input.closest("form")!);
  return input;
}

async function send(upload = true, disconnect = false, batch = false, localStage = false) {
  const local: Listing = { path: "D:\\work", parent: "D:\\", roots: [], entries: [] };
  const remote: Listing = { path: "/inbox", parent: "/", roots: [], entries: [] };
  const source = upload ? local : remote;
  const dest = upload ? remote : local;
  source.entries = [{ ...file }];
  if (batch) source.entries.push({ ...file, name: "waiting" });
  const temporary = upload || localStage ? part : null;
  const transfer = vi.fn().mockRejectedValueOnce({
    code: "uncertain", message: "保存结果未知", receipt: "proof", temporary, disconnected: disconnect,
  }).mockImplementation(async (r) => success(r));
  const check = vi.fn().mockImplementation(async (args) => success(args.transfer));
  const connect = vi.fn().mockImplementation(async () => remote);
  const status = vi.fn().mockResolvedValue({ connected: true, progress: null });
  const list = vi.fn().mockImplementation(async (args) => {
    const dir = args.remote ? remote : local;
    return { ...dir, path: args.path ?? dir.path, entries: dir.entries.map((e) => ({ ...e })) };
  });
  let session = 0;
  invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case "sftp_begin": return "session-" + (++session);
      case "sftp_connect": return connect();
      case "sftp_list": return list(args);
      case "sftp_transfer": return transfer(args.transfer);
      case "sftp_check_transfer": return check(args);
      case "sftp_status": return status(args);
    }
  });
  const view = (stale: boolean) => <StrictMode>
    <SftpWorkspace target={target} stale={stale} dark={false} back={vi.fn()} toggleTheme={vi.fn()} />
  </StrictMode>;
  const app = render(view(false));
  await screen.findByText("已连接");
  fireEvent.click(await screen.findByLabelText("选择 report"));
  if (batch) fireEvent.click(screen.getByLabelText("选择 waiting"));
  click(upload ? "上传" : "下载");
  await screen.findByText(/结果待核对/);
  if (disconnect) await screen.findByRole("button", { name: "重新连接" });
  else await waitFor(() => expect(button(upload ? "远程刷新" : "本地刷新").disabled).toBe(false));
  expect(transfer).toHaveBeenCalledTimes(1);
  function verifyChecks(count: number, sessionId = "session-1") {
    expect(check).toHaveBeenCalledTimes(count);
    const initial = transfer.mock.calls[0][0];
    const ids = new Set([initial.id]);
    for (const [args] of check.mock.calls) {
      expect(args).toEqual({ sessionId, receipt: "proof", temporary, transfer: { ...initial, id: args.transfer.id } });
      ids.add(args.transfer.id);
    }
    expect(ids.size).toBe(count + 1);
    expect(transfer).toHaveBeenCalledTimes(1);
  }
  return { local, remote, source, dest, check, transfer, connect, list, status, verifyChecks, expire: () => app.rerender(view(true)) };
}

beforeEach(() => { invoke.mockReset(); });
afterEach(cleanup);

describe("SFTP 待核对回执", () => {
  it.each([true, false])("首次未找到，目标稍后出现且源目录已移动时仍按原回执完成，上传=%s", async (upload) => {
    const app = await send(upload);
    app.check.mockRejectedValueOnce(missing);
    click(first);
    await screen.findByRole("button", { name: again });
    app.dest.entries = [{ ...file }];
    click(upload ? "远程刷新" : "本地刷新");
    await waitFor(() => expect(screen.getAllByLabelText("选择 report")).toHaveLength(2));
    app.list.mockRejectedValueOnce(new Error("原来源目录已移走"));
    click(upload ? "本地刷新" : "远程刷新");
    await screen.findByText(/原来源目录已移走/);
    expect(button(resend).disabled).toBe(true);
    expect(button(again).disabled).toBe(false);
    app.verifyChecks(1);
    click(again);
    await screen.findByText(/目标已核对/);
    app.verifyChecks(2);
    expect(screen.queryByText(/临时项目清理未确认/)).toBeNull();
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
  });

  it("再次核对时发现内容不同，仍展示临时路径，撤销重传入口并保留原依据", async () => {
    const app = await send();
    app.check.mockRejectedValueOnce(missing)
      .mockRejectedValueOnce({ code: "failed", message: "目标内容与原任务不一致" });
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
    click(first);
    fireEvent.click(await screen.findByRole("button", { name: again }));
    await screen.findByText(/目标内容与原任务不一致/);
    expect(screen.getByText("/inbox/" + part)).toBeTruthy();
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
    expect(screen.queryByRole("button", { name: "清除记录" })).toBeNull();
    app.verifyChecks(2);
    app.dest.entries = [{ ...file }];
    click(first);
    await screen.findByText(/目标已核对/);
    app.verifyChecks(3);
  });

  it.each(["目录超过 20000 项", "禁止列出目录", ""])("重连后在其他目录完成授权，按原目标只读核对。父目录错误 %s", async (error) => {
    const app = await send(true, true, true);
    app.connect.mockRejectedValueOnce({ directory: "主目录无法列出" });
    click("重新连接");
    await screen.findByText(/主目录无法列出/);
    expect(button(first).disabled).toBe(true);
    click(first);
    expect(app.check).not.toHaveBeenCalled();
    navigate("远程", "/accessible");
    await screen.findByText("已连接");
    if (error) {
      app.list.mockRejectedValueOnce(new Error(error));
      navigate("远程", "/inbox");
      await screen.findByText(new RegExp(error));
      expect(button("上传").disabled).toBe(true);
      expect(button("下载").disabled).toBe(true);
    }
    const lists = app.list.mock.calls.length;
    click(first);
    const prompt = screen.getByRole("dialog", { name: "核对原目标" });
    expect(prompt.textContent).toContain("/inbox/report");
    expect(prompt.textContent).toContain("/inbox/" + part);
    expect(prompt.textContent).not.toContain("/accessible/report");
    expect(app.check).not.toHaveBeenCalled();
    click("确认只读核对");
    await screen.findByText(/目标已核对/);
    app.verifyChecks(1, "session-2");
    expect(app.list).toHaveBeenCalledTimes(lists);
    expect(screen.getByText("待恢复 · 尚未开始")).toBeTruthy();
    if (error) expect(screen.getByText(new RegExp(error))).toBeTruthy();
  });

  it("下载的本地父目录无法列出时，取消和重新确认均不修改原路径", async () => {
    const app = await send(false);
    app.list.mockRejectedValueOnce(new Error("本地目录不可列举"));
    click("本地刷新");
    await screen.findByText(/本地目录不可列举/);
    click(first);
    expect(screen.getByRole("dialog").textContent).toContain("D:\\work\\report");
    click("取消");
    expect(app.check).not.toHaveBeenCalled();
    click(first);
    click("确认只读核对");
    await screen.findByText(/目标已核对/);
    app.verifyChecks(1);
    expect(screen.getByText(/本地目录不可列举/)).toBeTruthy();
  });

  it("在确认跨目录核对时配置已失效，弹窗关闭且原任务不能派发", async () => {
    const app = await send();
    const path = navigate("远程", "/elsewhere");
    await waitFor(() => expect(path.value).toBe("/elsewhere"));
    click(first);
    expect(button("确认只读核对").disabled).toBe(false);
    app.expire();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(button(first).disabled).toBe(true);
    click(first);
    expect(app.check).not.toHaveBeenCalled();
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });

  it("重传必须回原目录、确认刷新后的源版本，放弃回执后保留临时项提醒", async () => {
    const app = await send();
    app.check.mockRejectedValueOnce(missing);
    click(first);
    await screen.findByRole("button", { name: again });
    const path = navigate("远程", "/other");
    await waitFor(() => expect(path.value).toBe("/other"));
    click(resend);
    expect(screen.getByText(/两侧目录已切换/)).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    navigate("远程", app.remote.path);
    await waitFor(() => expect(path.value).toBe(app.remote.path));
    app.source.entries = [{ ...file, size: 70 }];
    click("本地刷新");
    await screen.findByText("70 B");
    click(resend);
    const dialog = screen.getByRole("dialog", { name: "重新传输当前版本" });
    expect(dialog.textContent).toContain("原记录　8 字节");
    expect(dialog.textContent).toContain("70 字节");
    expect(dialog.textContent).toContain("D:\\work\\report");
    expect(dialog.textContent).toContain("/inbox/report");
    expect(dialog.textContent).toContain("/inbox/" + part);
    app.source.entries = [{ ...file, size: 71 }];
    click("本地刷新");
    await screen.findByText("71 B");
    click(approve);
    expect(screen.getByRole("dialog").textContent).toContain("源目录已刷新，请重新确认");
    app.verifyChecks(1);
    click(approve);
    await screen.findByText(/已校验/);
    expect(app.transfer).toHaveBeenCalledTimes(2);
    expect(app.transfer.mock.calls[1][0]).toMatchObject({
      upload: true, name: file.name, localDir: app.local.path, remoteDir: app.remote.path, size: 71,
    });
    click("清除记录");
    expect(screen.getByText(/临时项目清理未确认/).textContent).toContain("/inbox/" + part);
    expect(screen.queryByRole("button", { name: again })).toBeNull();
  });
});

async function readyWithTarget(upload = true) {
  const app = await send(upload);
  app.dest.entries = [{ ...file }];
  click(upload ? "远程刷新" : "本地刷新");
  await waitFor(() => expect(screen.getAllByLabelText("选择 report")).toHaveLength(2));
  return app;
}

describe("SFTP 回执核对后的首次目标刷新", () => {
  it.each([
    { upload: true, entries: [] },
    { upload: true, entries: [{ ...file, size: 12 }] },
    { upload: false, entries: [] },
    { upload: false, entries: [{ ...file, kind: "folder", size: null }] },
  ])("导航失败后保留原目录，首次刷新仍参与核对，上传=$upload $entries", async ({ upload, entries }) => {
    const app = await readyWithTarget(upload);
    app.list.mockRejectedValueOnce(new Error("无权限打开另一个目录"));
    navigate(upload ? "远程" : "本地", upload ? "/denied" : "D:\\denied");
    await screen.findByText(/无权限打开另一个目录/);
    click("仍使用原目录");
    app.list.mockResolvedValueOnce({ ...app.dest, entries });
    click(first);
    await screen.findByText(/核对后刷新目录发现目标已消失或发生变化/);
    expect(screen.queryByText(/目标已核对/)).toBeNull();
    expect(button(first).disabled).toBe(false);
    click("返回");
    expect(screen.getByRole("dialog").textContent).toContain("待核对 1 项");
    click("留在此页");
    click(first);
    await screen.findByText(/目标已核对/);
    app.verifyChecks(2);
  });

  it("最初未见目标，核对后仍未见，保留回执至出现再核对", async () => {
    const app = await send();
    click(first);
    await screen.findByText(/核对后刷新目录发现目标已消失或发生变化/);
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
    app.dest.entries = [{ ...file }];
    click(first);
    await screen.findByText(/目标已核对/);
    app.verifyChecks(2);
  });

  it("同一次刷新返回另一个目录即使内容相同也不能清除回执", async () => {
    const app = await readyWithTarget();
    app.list.mockResolvedValueOnce({ ...app.dest, path: "/redirected" });
    click(first);
    await screen.findByText(/接收目录或会话已变化/);
    expect(screen.queryByText(/目标已核对/)).toBeNull();
    click(first);
    expect(screen.getByRole("dialog").textContent).toContain("/inbox/report");
    click("确认只读核对");
    await screen.findByText(/目标已核对/);
    app.verifyChecks(2);
  });

  it.each([true, false])("慢列表可停止等待，旧响应不会影响新核对，上传=%s", async (upload) => {
    const app = await send(upload, false, false, true);
    app.dest.entries = [{ ...file }];
    let finish!: (listing: Listing) => void;
    app.list.mockImplementationOnce(() => new Promise<Listing>((done) => { finish = done; }));
    click(first);
    await screen.findByText(/内容核对完成，正在刷新接收目录/);
    expect(button("取消 report").textContent).toBe("停止等待");
    click("取消 report");
    await screen.findByText(/已停止等待接收目录刷新/);
    expect(screen.getByText((upload ? "/inbox/" : "D:\\work\\") + part)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "仍使用原目录" })).toBeNull();
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
    expect(invoke.mock.calls.some(([name]) => name === "sftp_cancel")).toBe(false);
    app.verifyChecks(1);
    click(upload ? "远程刷新" : "本地刷新");
    await waitFor(() => expect(screen.getAllByLabelText("选择 report")).toHaveLength(2));
    click(first);
    await screen.findByText(/目标已核对/);
    await act(async () => { finish({ ...app.dest, path: "/stale", entries: [] }); });
    expect((screen.getByLabelText((upload ? "远程" : "本地") + "路径") as HTMLInputElement).value)
      .toBe(app.dest.path);
    expect(screen.getByText(/目标已核对/)).toBeTruthy();
    app.verifyChecks(2);
  });

  it("慢本地列表返回前可安全离页，保留未核对提醒且不等待文件系统", async () => {
    const app = await readyWithTarget(false);
    let finish!: (listing: Listing) => void;
    app.list.mockImplementationOnce(() => new Promise<Listing>((done) => { finish = done; }));
    click(first);
    await screen.findByText(/正在刷新接收目录/);
    click("返回");
    click("停止等待并返回");
    const exit = await screen.findByRole("dialog", { name: "还有任务待处理" });
    expect(exit.textContent).toContain("D:\\work\\report");
    await act(async () => { finish(app.dest); });
    expect(screen.queryByText(/目标已核对/)).toBeNull();
    expect(screen.getByRole("dialog").textContent).toContain("待核对 1 项");
    expect(invoke.mock.calls.some(([name]) => name === "sftp_cancel")).toBe(false);
    app.verifyChecks(1);
  });

  it.each([
    { upload: true, change: "消失", entries: [] },
    { upload: false, change: "消失", entries: [] },
    { upload: true, change: "大小变化", entries: [{ ...file, size: 9 }] },
    { upload: false, change: "类型变化", entries: [{ ...file, kind: "folder", size: null }] },
  ])("原目标$change 时保留原回执，不能直接重发，上传=$upload", async ({ upload, entries }) => {
    const app = await readyWithTarget(upload);
    app.check.mockRejectedValueOnce(missing);
    click(first);
    await screen.findByRole("button", { name: again });
    expect(button(resend).disabled).toBe(false);
    const before = app.list.mock.calls.length;
    app.list.mockResolvedValueOnce({ ...app.dest, entries });
    click(again);
    await screen.findByText(/核对后刷新目录发现目标已消失或发生变化/);
    expect(app.list).toHaveBeenCalledTimes(before + 1);
    expect(app.list).toHaveBeenLastCalledWith({
      remote: upload, path: app.dest.path, sessionId: upload ? "session-1" : null,
    });
    expect(screen.queryByText(/目标已核对/)).toBeNull();
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
    expect(screen.queryByRole("button", { name: "清除记录" })).toBeNull();
    expect(screen.getByText(upload ? "/inbox/report" : "D:\\work\\report")).toBeTruthy();
    if (upload) expect(screen.getByText("/inbox/" + part)).toBeTruthy();
    app.verifyChecks(2);
    click(first);
    await screen.findByText(/目标已核对/);
    app.verifyChecks(3);
  });

  it.each([true, false])("仅第一份有效列表用于提示，后续刷新不改写核对结论，首次读取失败=%s", async (denied) => {
    const app = await readyWithTarget();
    const before = app.list.mock.calls.length;
    if (denied) app.list.mockRejectedValueOnce(new Error("拒绝列出已核对的目录"));
    click(first);
    await screen.findByText(/目标已核对/);
    expect(app.list).toHaveBeenCalledTimes(before + 1);
    if (denied) {
      expect(screen.getByText(/拒绝列出已核对的目录/)).toBeTruthy();
      expect(app.status).toHaveBeenCalledWith({ sessionId: "session-1" });
    }
    app.dest.entries = [];
    click("远程刷新");
    await waitFor(() => expect(screen.getAllByLabelText("选择 report")).toHaveLength(1));
    expect(screen.getByText(/目标已核对/)).toBeTruthy();
    expect(screen.queryByText(/结果待核对/)).toBeNull();
    app.verifyChecks(1);
  });

  it.each([false, true])("首次远程刷新掉线或无法确认连接时保留回执，状态查询报错=%s", async (unavailable) => {
    const app = await readyWithTarget();
    app.list.mockImplementationOnce(async () => {
      if (unavailable) app.status.mockRejectedValueOnce(Error("会话已关闭"));
      else app.status.mockResolvedValueOnce({ connected: false, progress: null });
      throw Error("远程连接中断");
    });
    click(first);
    await screen.findByRole("button", { name: "重新连接" });
    expect(app.status).toHaveBeenCalledWith({ sessionId: "session-1" });
    expect(screen.getByText("/inbox/" + part)).toBeTruthy();
    expect(screen.queryByText(/目标已核对/)).toBeNull();
    expect(button(first).disabled).toBe(true);
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
    app.verifyChecks(1);
    click("重新连接");
    await waitFor(() => expect(button(first).disabled).toBe(false));
    expect(app.check).toHaveBeenCalledTimes(1);
    click(first);
    await screen.findByText(/目标已核对/);
    expect(app.check).toHaveBeenLastCalledWith(expect.objectContaining({
      sessionId: "session-2", receipt: "proof", temporary: part,
    }));
    expect(app.transfer).toHaveBeenCalledTimes(1);
  });

  it("远程目录失败后等待连接状态也可中止，迟到状态不能断开会话", async () => {
    const app = await readyWithTarget();
    let finish!: () => void;
    app.list.mockImplementationOnce(async () => {
      app.status.mockImplementationOnce(() => new Promise((resolve) => {
        finish = () => resolve({ connected: false, progress: null });
      }));
      throw Error("目录读取失败");
    });
    click(first);
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    click("取消 report");
    await screen.findByText(/已停止等待接收目录刷新/);
    await act(async () => { finish(); });
    expect(screen.getByText("已连接")).toBeTruthy();
    expect(button(first).disabled).toBe(false);
    expect(screen.queryByText(/目标已核对/)).toBeNull();
    expect(invoke.mock.calls.some(([cmd]) => cmd === "sftp_cancel")).toBe(false);
    app.verifyChecks(1);
  });

  it("同一接收目录仍在刷新，明确授权只读核对也不提前清掉回执", async () => {
    const app = await readyWithTarget(false);
    let finish!: () => void;
    app.list.mockImplementationOnce(() => new Promise((resolve) => {
      finish = () => resolve({ ...app.dest, entries: [] });
    }));
    click("本地刷新");
    click(first);
    click("确认只读核对");
    await screen.findByText(/接收目录正在切换或尚未重新读取/);
    await act(async () => { finish(); });
    expect(screen.queryByText(/目标已核对/)).toBeNull();
    expect(button(first).disabled).toBe(false);
    expect(screen.queryByRole("button", { name: resend })).toBeNull();
    app.verifyChecks(1);
    click(first);
    await screen.findByText(/目标已核对/);
    app.verifyChecks(2);
  });

  it("核对尚未返回时切到其他目录，不读取旧路径或用新目录的空列表推翻核对", async () => {
    const app = await readyWithTarget();
    let finish!: () => void;
    app.check.mockImplementationOnce(({ transfer }: { transfer: Request }) => new Promise((resolve) => {
      finish = () => resolve(success(transfer));
    }));
    click(first);
    await waitFor(() => expect(app.check).toHaveBeenCalledTimes(1));
    app.dest.entries = [];
    navigate("远程", "/other");
    await waitFor(() => expect(screen.getAllByLabelText("选择 report")).toHaveLength(1));
    const before = app.list.mock.calls.length;
    finish();
    await screen.findByText(/目标已核对/);
    expect(app.list).toHaveBeenCalledTimes(before);
    expect((screen.getByLabelText("远程路径") as HTMLInputElement).value).toBe("/other");
    app.verifyChecks(1);
  });
});
