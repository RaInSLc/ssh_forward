import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { SftpWorkspace } from "./SftpWorkspace";
import { sizeLabel, type Entry, type Request, type Target } from "./model";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const target: Target = {
  id: "b", name: "B", expectedPath: "fixture/config.json", expectedGeneration: 7,
  jump: "A", address: "guest@b.example.test:22",
};
const entry = (name: string, kind: Entry["kind"] = "file"): Entry =>
  ({ name, kind, size: kind === "file" ? 43 : null, modified: 1773100000 });
const local = {
  path: "D:\\资料", roots: ["D:\\", "E:\\"], parent: "D:\\",
  entries: [entry("目录", "folder"), entry("text 1.txt"), entry(".hidden"), entry("text 2.txt"), entry("link", "link")],
};
const remote = {
  path: "/home/test", roots: [], parent: "/home",
  entries: [entry("reports", "folder"), entry("a[1].pdf")],
};
const status = { connected: true, progress: null };
const props = { target, dark: false, stale: false, back: vi.fn(), toggleTheme: vi.fn() };
const success = (request: Request) => ({
  id: request.id, finished: 1, items: 1, bytes: request.size ?? 0, total: request.size ?? 0, scanning: false,
});
const transfer = vi.fn();
const calls = (command: string) => invoke.mock.calls.filter(([name]) => name === command);
const button = (name: string) => screen.getByRole("button", { name });
const row = (name: string) => screen.getByRole("option", { name });
const pane = (name: string) => screen.getByRole("region", { name: name + "文件" });
const current = (which: string) => screen.getByLabelText(which + "路径") as HTMLInputElement;

async function show() {
  const app = render(<StrictMode><SftpWorkspace {...props} /></StrictMode>);
  await screen.findByText("已连接");
  await screen.findByText("text 1.txt");
  return app;
}

const data = () => {
  const store = new Map<string, string>();
  return { setData: (key: string, value: string) => store.set(key, value),
    getData: (key: string) => store.get(key) ?? "", dropEffect: "", effectAllowed: "" };
};

beforeEach(() => {
  vi.clearAllMocks();
  transfer.mockReset().mockImplementation(async (r) => success(r));
  invoke.mockImplementation(async (name, args) => {
    switch (name) {
      case "sftp_begin": return "token";
      case "sftp_connect": return remote;
      case "sftp_list": {
        if (args.path === "/blocked") throw Error("远程权限不足");
        const dir = args.remote ? remote : local;
        return { ...dir, path: args.path ?? dir.path };
      }
      case "sftp_status": return status;
      case "sftp_transfer": return transfer(args.transfer);
      case "sftp_cancel": return true;
    }
  });
});
afterEach(cleanup);

describe("内置文件管理", () => {
  it.each([
    ["本地", "远程", "text 1.txt", true],
    ["远程", "本地", "a[1].pdf", false],
  ] as const)("从%s拖到%s会固定方向和目录，完成后仅刷新接收端", async (from, to, name, upload) => {
    await show();
    const item = within(pane(from)).getByRole("option", { name });
    const dt = data();
    fireEvent.dragStart(item, { dataTransfer: dt });
    fireEvent.dragOver(pane(to), { dataTransfer: dt });
    expect(dt.dropEffect).toBe("copy");
    const label = upload ? "上传" : "下载";
    expect(screen.getByText("松开以" + label + "到")).toBeTruthy();
    fireEvent.drop(pane(to), { dataTransfer: dt });
    fireEvent.dragEnd(item, { dataTransfer: dt });
    await screen.findByText(/已完成 ·/);
    expect(calls("sftp_begin")).toHaveLength(1);
    expect(transfer).toHaveBeenCalledTimes(1);
    expect(transfer.mock.calls[0][0]).toMatchObject({
      name, upload, kind: "file", size: 43, localDir: local.path, remoteDir: remote.path,
    });
    await waitFor(() => expect(calls("sftp_list")).toHaveLength(2));
    expect(calls("sftp_list")[1][1]).toMatchObject({ remote: upload, path: upload ? remote.path : local.path });
  });

  it("拒绝同栏、来自其他页面的载荷、链接，以及编辑中尚未打开的目标路径", async () => {
    await show();
    const dt = data();
    fireEvent.dragStart(row("text 1.txt"), { dataTransfer: dt });
    fireEvent.drop(pane("本地"), { dataTransfer: dt });
    fireEvent.drop(pane("远程"), { dataTransfer: dt });
    expect(row("link").draggable).toBe(false);
    fireEvent.change(current("远程"), { target: { value: "/blocked" } });
    expect(row("text 1.txt").draggable).toBe(false);
    expect(button("上传").hasAttribute("disabled")).toBe(true);
    fireEvent.submit(current("远程").closest("form")!);
    await screen.findByText(/远程权限不足/);
    expect(current("远程").value).toBe(remote.path);
    expect(transfer).not.toHaveBeenCalled();
  });

  it("进入目录、搜索、隐藏项和新建文件夹不会触发传输", async () => {
    await show();
    fireEvent.doubleClick(row("目录"));
    await waitFor(() => expect(current("本地").value).toBe(local.path + "\\目录"));
    expect(screen.queryByText(".hidden")).toBeNull();
    fireEvent.click(button("隐藏项"));
    expect(row(".hidden")).toBeTruthy();
    fireEvent.click(button("本地搜索"));
    fireEvent.change(screen.getByLabelText("搜索本地"), { target: { value: "text 1" } });
    expect(screen.queryByText("text 2.txt")).toBeNull();
    fireEvent.click(button("远程新建文件夹"));
    fireEvent.change(screen.getByLabelText("远程新文件夹名称"), { target: { value: "project A" } });
    fireEvent.click(button("创建"));
    await waitFor(() => expect(calls("sftp_mkdir")).toHaveLength(1));
    expect(calls("sftp_mkdir")[0][1]).toEqual({
      sessionId: "token", path: remote.path, name: "project A", remote: true,
    });
    expect(transfer).not.toHaveBeenCalled();
  });

  it("多选顺序传输，单项失败不会阻止下一项，换目录不能重试到旧位置", async () => {
    await show();
    transfer.mockRejectedValueOnce("已存在同名文件");
    fireEvent.click(row("text 1.txt"));
    fireEvent.click(row("text 2.txt"), { ctrlKey: true });
    fireEvent.click(button("上传"));
    await screen.findByText(/已完成 ·/);
    expect(transfer.mock.calls.map(([req]) => req.name)).toEqual(["text 1.txt", "text 2.txt"]);
    expect(screen.getByText("已存在同名文件")).toBeTruthy();
    fireEvent.doubleClick(row("reports"));
    await waitFor(() => expect(current("远程").value).toBe(remote.path + "/reports"));
    fireEvent.click(button("重试 text 1.txt"));
    expect(await screen.findByText(/两侧目录已切换/)).toBeTruthy();
    expect(transfer).toHaveBeenCalledTimes(2);
  });

  it("有任务时返回需要确认，取消按任务令牌发送，等待中的文件不启动", async () => {
    let reject!: (error: string) => void;
    transfer.mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
    await show();
    fireEvent.click(screen.getByLabelText("选择 text 1.txt"));
    fireEvent.click(screen.getByLabelText("选择 text 2.txt"));
    fireEvent.click(button("上传"));
    await waitFor(() => expect(transfer).toHaveBeenCalledTimes(1));
    fireEvent.click(button("返回"));
    expect(props.back).not.toHaveBeenCalled();
    fireEvent.click(button("取消传输并返回"));
    await waitFor(() => expect(calls("sftp_cancel")).toHaveLength(1));
    expect(calls("sftp_cancel")[0][1]).toEqual({ sessionId: "token", jobId: transfer.mock.calls[0][0].id });
    await act(async () => { reject("传输已取消"); });
    await waitFor(() => expect(props.back).toHaveBeenCalledTimes(1));
    expect(transfer).toHaveBeenCalledTimes(1);
  });

  it("配置失效立即关闭，恢复快照后不自行重连", async () => {
    const app = await show();
    app.rerender(<StrictMode><SftpWorkspace {...props} stale /></StrictMode>);
    await screen.findByText(/服务器配置已变化/);
    app.rerender(<StrictMode><SftpWorkspace {...props} /></StrictMode>);
    await act(async () => { await Promise.resolve(); });
    expect(calls("sftp_close")).toEqual([["sftp_close", { sessionId: "token" }]]);
    expect(calls("sftp_begin")).toHaveLength(1);
    for (const name of ["SSH 命令行", "SFTP 命令行"]) {
      expect(button(name).hasAttribute("disabled")).toBe(true);
      fireEvent.click(button(name));
    }
    expect(calls("open_host_ssh")).toHaveLength(0);
    expect(calls("open_host_sftp")).toHaveLength(0);
  });

  it.each([["SSH", "open_host_ssh"], ["SFTP", "open_host_sftp"]])(
    "%s 启动期间防止重复或交叉提交，失败后可重试且保留双栏选择",
    async (client, command) => {
      await show();
      fireEvent.click(screen.getByLabelText("选择 text 1.txt"));
      let reject!: (reason: string) => void;
      invoke.mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
      const action = button(client + " 命令行");
      fireEvent.click(action);
      expect(action.getAttribute("aria-busy")).toBe("true");
      for (const name of ["SSH 命令行", "SFTP 命令行"]) {
        expect(button(name).hasAttribute("disabled")).toBe(true);
        fireEvent.click(button(name));
      }
      expect(calls(command)).toHaveLength(1);
      await act(async () => { reject("客户端不可用"); });
      await screen.findByText(client + " 命令行打开失败，客户端不可用");
      expect(action.hasAttribute("disabled")).toBe(false);
      expect((screen.getByLabelText("选择 text 1.txt") as HTMLInputElement).checked).toBe(true);
      invoke.mockResolvedValueOnce(client + " 已请求启动");
      fireEvent.click(action);
      await screen.findByText(client + " 已请求启动");
      expect(calls(command)).toHaveLength(2);
      expect(calls("sftp_close")).toHaveLength(0);
    },
  );

  it.each(["本地", "远程"])("%s导航失败后先锁住传输，明确使用原目录才恢复", async (which) => {
    await show();
    const source = which === "远程" ? "text 1.txt" : "a[1].pdf";
    const send = which === "远程" ? "上传" : "下载";
    fireEvent.click(row(source));
    fireEvent.change(current(which), { target: { value: "/blocked" } });
    fireEvent.submit(current(which).closest("form")!);
    await screen.findByText(/远程权限不足/);
    expect(button(send).hasAttribute("disabled")).toBe(true);
    expect(row(source).draggable).toBe(false);
    fireEvent.click(button(send));
    expect(transfer).not.toHaveBeenCalled();
    fireEvent.click(button("仍使用原目录"));
    fireEvent.click(button(send));
    await screen.findByText(/已完成 ·/);
    expect(transfer).toHaveBeenCalledTimes(1);
  });

  it("登录后主目录受限可输入绝对路径，不重连也不提前传输", async () => {
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((name, args) => name === "sftp_connect"
      ? Promise.reject({ directory: "目录权限不足" }) : original(name, args));
    const app = render(<StrictMode><SftpWorkspace {...props} /></StrictMode>);
    await screen.findByText(/目录权限不足/);
    expect(current("远程").disabled).toBe(false);
    expect(button("本地新建文件夹").hasAttribute("disabled")).toBe(true);
    expect(row("text 1.txt").draggable).toBe(false);
    fireEvent.change(current("远程"), { target: { value: "/inbox" } });
    fireEvent.submit(current("远程").closest("form")!);
    await screen.findByText("已连接");
    expect(current("远程").value).toBe("/inbox");
    expect(calls("sftp_connect")).toHaveLength(1);
    expect(calls("sftp_begin")).toHaveLength(1);
    app.unmount();
  });

  it("发布回执丢失暂停后续项，重连后先只读核对，不自行重发", async () => {
    transfer.mockRejectedValueOnce({
      code: "uncertain", message: "结果待核对", disconnected: true, receipt: "expected-hash",
    });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((name, args) => {
      if (name === "sftp_check_transfer") return Promise.resolve(success(args.transfer));
      if (name === "sftp_list" && args.remote) {
        return Promise.resolve({ ...remote, entries: [...remote.entries, entry("text 1.txt")] });
      }
      return original(name, args);
    });
    await show();
    fireEvent.click(screen.getByLabelText("选择 text 1.txt"));
    fireEvent.click(screen.getByLabelText("选择 text 2.txt"));
    fireEvent.click(button("上传"));
    await screen.findByRole("button", { name: "重新连接" });
    expect(transfer).toHaveBeenCalledTimes(1);
    fireEvent.click(button("重新连接"));
    await screen.findByText("已连接");
    expect(transfer).toHaveBeenCalledTimes(1);
    fireEvent.click(button("核对目标 text 1.txt"));
    await screen.findByText(/已完成 ·/);
    expect(screen.getByText(/目标已核对/)).toBeTruthy();
    expect(calls("sftp_check_transfer")[0][1]).toMatchObject({
      receipt: "expected-hash", transfer: { name: "text 1.txt", remoteDir: remote.path },
    });
    expect(transfer).toHaveBeenCalledTimes(1);
    fireEvent.click(button("恢复 text 2.txt"));
    expect(transfer).toHaveBeenCalledTimes(1);
    fireEvent.click(button("确认传输当前版本"));
    await waitFor(() => expect(transfer).toHaveBeenCalledTimes(2));
    expect(transfer.mock.calls[1][0].name).toBe("text 2.txt");
  });

  it("源已变化时展示刷新后的版本，需明确确认后才发送", async () => {
    transfer.mockRejectedValueOnce({ code: "changed", message: "源文件已变化", disconnected: false });
    await show();
    fireEvent.click(row("text 1.txt"));
    fireEvent.click(button("上传"));
    await screen.findByText(/源文件已变化/);
    const next = { ...local, entries: [{ ...entry("text 1.txt"), size: 908 }] };
    invoke.mockResolvedValueOnce(next);
    fireEvent.click(button("本地刷新"));
    await screen.findByText("908 B");
    fireEvent.click(button("重试 text 1.txt"));
    expect(transfer).toHaveBeenCalledTimes(1);
    fireEvent.click(button("确认传输当前版本"));
    await screen.findByText(/已完成 ·/);
    expect(transfer.mock.calls[1][0].size).toBe(908);
  });

  it("离开时没有丢掉临时文件归属和清理提示", async () => {
    let fail!: (reason: unknown) => void;
    transfer.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
    await show();
    fireEvent.click(row("text 1.txt"));
    fireEvent.click(button("上传"));
    await waitFor(() => expect(transfer).toHaveBeenCalledTimes(1));
    fireEvent.click(button("返回"));
    fireEvent.click(button("取消传输并返回"));
    await waitFor(() => expect(calls("sftp_cancel")).toHaveLength(1));
    await act(async () => fail({ code: "failed", disconnected: true, message: "断开",
      temporary: ".ssh-forward-example.part" }));
    await waitFor(() => expect(props.back).toHaveBeenCalledTimes(1));
    expect(props.back.mock.calls[0][0]).toContain("/home/test/.ssh-forward-example.part");
    expect(props.back.mock.calls[0][0]).toContain("B");
  });

  it("核对内容不同或中途再次断线都保留原证据，不改用写操作", async () => {
    transfer.mockRejectedValueOnce({
      code: "uncertain", message: "未收到回执", disconnected: true,
      receipt: "original", temporary: ".ssh-forward-test.part",
    });
    const check = vi.fn()
      .mockRejectedValueOnce({ code: "failed", message: "不一致" })
      .mockRejectedValueOnce({ code: "failed", message: "再次断线", disconnected: true });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((name, args) => name === "sftp_check_transfer" ? check(args) : original(name, args));
    await show();
    fireEvent.click(row("text 1.txt"));
    fireEvent.click(button("上传"));
    fireEvent.click(await screen.findByRole("button", { name: "重新连接" }));
    await screen.findByText("已连接");
    fireEvent.click(button("核对目标 text 1.txt"));
    await screen.findByText(/不一致/);
    expect(screen.queryByRole("button", { name: "重试 text 1.txt" })).toBeNull();
    fireEvent.click(button("核对目标 text 1.txt"));
    await screen.findByRole("button", { name: "重新连接" });
    expect(check.mock.calls.map(([args]) => args.receipt)).toEqual(["original", "original"]);
    expect(transfer).toHaveBeenCalledTimes(1);
    fireEvent.click(button("返回"));
    expect(props.back).not.toHaveBeenCalled();
    fireEvent.click(button("确认离开"));
    const notice = props.back.mock.calls[0][0];
    expect(notice).toContain("/home/test/text 1.txt");
    expect(notice).toContain("/home/test/.ssh-forward-test.part");
  });

  it("核对未找到目标时仍保留原回执和临时路径，重传须另行确认", async () => {
    transfer.mockRejectedValueOnce({
      code: "uncertain", message: "回执丢失", disconnected: true,
      receipt: "original", temporary: ".ssh-forward-end.part",
    });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((name, args) => name === "sftp_check_transfer"
      ? Promise.reject({ code: "missing", message: "未找到最终目标" }) : original(name, args));
    await show();
    fireEvent.click(row("text 1.txt"));
    fireEvent.click(button("上传"));
    fireEvent.click(await screen.findByRole("button", { name: "重新连接" }));
    await screen.findByText("已连接");
    fireEvent.click(button("核对目标 text 1.txt"));
    await screen.findByRole("button", { name: "再次核对 text 1.txt" });
    expect(transfer).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("button", { name: "清除记录" })).toBeNull();
    expect(screen.getByText("/home/test/.ssh-forward-end.part")).toBeTruthy();
    fireEvent.click(button("重新传输当前版本 text 1.txt"));
    expect(screen.getByRole("dialog").textContent).toContain("放弃原回执");
    fireEvent.click(button("取消"));
    fireEvent.click(button("再次核对 text 1.txt"));
    await screen.findByRole("button", { name: "再次核对 text 1.txt" });
    expect(calls("sftp_check_transfer").map(([, args]) => args.receipt)).toEqual(["original", "original"]);
    expect(transfer).toHaveBeenCalledTimes(1);
  });

  it("下载到两个目录后只刷新当前目录，不重置仍有效的选择", async () => {
    const resolve: Array<() => void> = [];
    transfer.mockImplementation((r) => new Promise((done) => resolve.push(() => done(success(r)))));
    await show();
    fireEvent.click(row("a[1].pdf"));
    fireEvent.click(button("下载"));
    await waitFor(() => expect(resolve).toHaveLength(1));
    fireEvent.doubleClick(row("目录"));
    await waitFor(() => expect(current("本地").value).toBe(local.path + "\\目录"));
    fireEvent.click(button("下载"));
    await screen.findByText("等待传输");
    fireEvent.change(current("本地"), { target: { value: local.path } });
    fireEvent.submit(current("本地").closest("form")!);
    await waitFor(() => expect((button("下载") as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(row("text 1.txt"));
    const before = calls("sftp_list").length;
    await act(async () => resolve[0]());
    await waitFor(() => expect(resolve).toHaveLength(2));
    await act(async () => resolve[1]());
    await waitFor(() => expect(calls("sftp_list")).toHaveLength(before + 1));
    expect(calls("sftp_list").at(-1)?.[1]).toMatchObject({ remote: false, path: local.path });
    expect((screen.getByLabelText("选择 text 1.txt") as HTMLInputElement).checked).toBe(true);
    expect(transfer.mock.calls[1][0].localDir).toBe(local.path + "\\目录");
  });

  it("编辑接收目录时完成下载不会重置输入，取消编辑后补刷新", async () => {
    let finish!: () => void;
    transfer.mockImplementation((r) => new Promise((done) => { finish = () => done(success(r)); }));
    await show();
    fireEvent.click(row("a[1].pdf"));
    fireEvent.click(button("下载"));
    await waitFor(() => expect(transfer).toHaveBeenCalledTimes(1));
    fireEvent.change(current("本地"), { target: { value: "E:\\work" } });
    const before = calls("sftp_list").length;
    await act(async () => finish());
    await screen.findByText(/已完成 · 已校验/);
    expect(calls("sftp_list")).toHaveLength(before);
    expect(current("本地").value).toBe("E:\\work");
    fireEvent.keyDown(current("本地"), { key: "Escape" });
    await waitFor(() => expect(calls("sftp_list")).toHaveLength(before + 1));
    expect(current("本地").value).toBe(local.path);
  });

  it("以二进制单位展示文件大小，区分空文件和未知值", () => {
    expect(sizeLabel(null)).toBe("—");
    expect(sizeLabel(0)).toBe("0 B");
    expect(sizeLabel(1536)).toBe("1.5 KiB");
    expect(sizeLabel(2 ** 32)).toBe("4 GiB");
  });
});
