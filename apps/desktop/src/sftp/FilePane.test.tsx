import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { SftpWorkspace } from "./SftpWorkspace";
import { useFiles } from "./useFiles";
import type { Entry, Listing, Target } from "./model";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const target: Target = {
  id: "b", name: "B", address: "b.example.test", expectedPath: "fixture/config.json", expectedGeneration: 1,
};
const entry = (name: string, kind: Entry["kind"] = "file"): Entry =>
  ({ name, kind, modified: 42, size: kind === "file" ? 9 : null });
const local: Listing = { path: "D:\\test", roots: [], parent: "D:\\", entries: [entry("upload.bin")] };
const remote: Listing = { path: "/inbox", roots: [], parent: "/", entries: [entry("one.bin"), entry("two.bin")] };
type Query = { sessionId: string | null; remote: boolean; path: string | null };
const list = vi.fn<(query: Query) => Promise<Listing>>();
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const row = (name: string) => screen.getByRole("option", { name });
const address = (side: string) => screen.getByLabelText(side + "路径") as HTMLInputElement;
const commands = (name: string) => invoke.mock.calls.filter(([command]) => command === name);

beforeEach(() => {
  let serial = 0;
  list.mockReset().mockImplementation(async (q) => q.remote ? remote : local);
  invoke.mockReset().mockImplementation(async (name, args) => {
    switch (name) {
      case "sftp_begin": return "token-" + ++serial;
      case "sftp_connect": return remote;
      case "sftp_list": return list(args);
      case "sftp_status": return { connected: true, progress: null };
      case "sftp_transfer":
        if (args.transfer.name === "two.bin") {
          throw { code: "failed", disconnected: true, message: "传输中断" };
        }
        return { id: args.transfer.id, bytes: 9, total: 9, finished: 1, items: 1, scanning: false };
    }
  });
});
afterEach(cleanup);

async function openWorkspace() {
  render(<SftpWorkspace target={target} back={vi.fn()} dark={false} toggleTheme={vi.fn()} stale={false} />);
  await screen.findByText("已连接");
  await screen.findByText("upload.bin");
}

describe("双栏目录与断线刷新", () => {
  it.each([
    ["远程", "/blocked", "upload.bin", "上传"],
    ["本地", "D:\\blocked", "one.bin", "下载"],
  ])("%s刷新重试失败路径，不会默认切回旧目标", async (side, path, source, action) => {
    await openWorkspace();
    list.mockImplementation(async (q) => {
      if (q.path === path) throw Error("拒绝访问");
      return q.remote ? remote : local;
    });
    fireEvent.click(row(source));
    fireEvent.change(address(side), { target: { value: path } });
    fireEvent.submit(address(side).closest("form")!);
    await screen.findByText(/拒绝访问/);
    expect(button("前往" + side + "目录").disabled).toBe(true);
    expect(button(side + "刷新").title).toContain(path);
    fireEvent.click(button(side + "刷新"));
    await waitFor(() => expect(button(side + "刷新").disabled).toBe(false));
    expect(list.mock.calls.map(([q]) => q.path)).toEqual([null, path, path]);
    expect(button(action).disabled).toBe(true);
    expect(row(source).draggable).toBe(false);
    expect(commands("sftp_transfer")).toHaveLength(0);
    fireEvent.click(button("仍使用原目录"));
    expect(button(action).disabled).toBe(false);
    fireEvent.click(button(side + "刷新"));
    await waitFor(() => expect(button(action).disabled).toBe(false));
    expect(list.mock.calls.at(-1)?.[0].path).toBe(side === "远程" ? remote.path : local.path);
  });

  it("主目录请求失败后的刷新仍请求主目录，成功读取后解除阻止", async () => {
    await openWorkspace();
    list.mockRejectedValueOnce(Error("主目录不可读")).mockResolvedValueOnce({ ...remote, path: "/home" });
    fireEvent.click(row("upload.bin"));
    fireEvent.click(button("远程主目录"));
    await screen.findByText(/主目录不可读/);
    expect(button("上传").disabled).toBe(true);
    fireEvent.click(button("远程刷新"));
    await waitFor(() => expect(address("远程").value).toBe("/home"));
    expect(list.mock.calls.slice(-2).map(([q]) => q.path)).toEqual([null, null]);
    expect(button("上传").disabled).toBe(false);
    expect(commands("sftp_transfer")).toHaveLength(0);
  });

  it("后续下载断线时，已保存文件自动显示且本地仍可刷新", async () => {
    await openWorkspace();
    list.mockResolvedValueOnce({ ...local, entries: [entry("one.bin")] })
      .mockResolvedValueOnce({ ...local, entries: [entry("one.bin"), entry("another.bin")] });
    fireEvent.click(screen.getByLabelText("全选远程"));
    fireEvent.click(button("下载"));
    await screen.findByRole("button", { name: "重新连接" });
    const left = within(screen.getByRole("region", { name: "本地文件" }));
    await left.findByRole("option", { name: "one.bin" });
    expect(left.queryByText("two.bin")).toBeNull();
    expect(button("远程刷新").disabled).toBe(true);
    expect(button("本地刷新").disabled).toBe(false);
    fireEvent.click(button("本地刷新"));
    await left.findByRole("option", { name: "another.bin" });
    const localQuery = { sessionId: null, remote: false, path: local.path };
    expect(list.mock.calls.slice(1)).toEqual([[localQuery], [localQuery]]);
    expect(commands("sftp_transfer")).toHaveLength(2);
    expect(commands("sftp_begin")).toHaveLength(1);
  });

  it("重连会丢弃延迟的本地刷新和旧会话刷新请求", async () => {
    const { result } = renderHook(() => useFiles(target, false));
    await waitFor(() => expect(result.current.phase).toBe("online"));
    const old = result.current.sessionId;
    let resolve!: (listing: Listing) => void;
    list.mockImplementationOnce(() => new Promise<Listing>((done) => { resolve = done; }))
      .mockResolvedValueOnce({ ...local, entries: [entry("new.bin")] });
    act(() => { result.current.refreshDestination("local", local.path, old); });
    act(() => result.current.disconnect());
    act(() => result.current.reconnect());
    await waitFor(() => expect(result.current.local.listing?.entries[0].name).toBe("new.bin"));
    await act(async () => resolve({ ...local, entries: [entry("late.bin")] }));
    expect(result.current.local.listing?.entries[0].name).toBe("new.bin");
    expect(result.current.sessionId).not.toBe(old);
    const before = list.mock.calls.length;
    act(() => {
      result.current.refreshDestination("local", local.path, old);
      result.current.refreshDestination("remote", remote.path, old);
    });
    expect(list).toHaveBeenCalledTimes(before);
  });

  it("仅有点文件时显示数量及整目录传输范围，开启隐藏项后可见", async () => {
    await openWorkspace();
    list.mockResolvedValueOnce({ ...local, entries: [entry(".hidden"), entry(".part")] });
    fireEvent.click(button("本地刷新"));
    await screen.findByText("有 2 个隐藏项目");
    expect(screen.getByText(/传输整个文件夹时会包含隐藏项/)).toBeTruthy();
    expect(screen.queryByText("此目录为空")).toBeNull();
    fireEvent.click(button("隐藏项"));
    expect(row(".hidden")).toBeTruthy();
    expect(row(".part")).toBeTruthy();
    list.mockResolvedValueOnce({ ...remote, entries: [entry("tree", "folder")] });
    fireEvent.click(button("远程刷新"));
    fireEvent.click(await screen.findByRole("option", { name: "tree" }));
    expect(screen.getByText(/文件夹传输包含隐藏项/)).toBeTruthy();
  });
});

const checked = (name: string) => (screen.getByLabelText("选择 " + name) as HTMLInputElement).checked;
const pane = (side: string) => screen.getByRole("region", { name: side + "文件" });

function drag(name: string) {
  const data = new Map<string, string>();
  const dataTransfer = {
    setData: (type: string, value: string) => data.set(type, value),
    getData: (type: string) => data.get(type) ?? "",
    effectAllowed: "", dropEffect: "",
  };
  fireEvent.dragStart(row(name), { dataTransfer });
  return { dataTransfer };
}

const directions = [
  { side: "本地", dir: local, to: "远程", send: "上传", incoming: "one.bin", receive: "下载" },
  { side: "远程", dir: remote, to: "本地", send: "下载", incoming: "upload.bin", receive: "上传" },
];

describe("勾选只属于当前会话和选中时的文件版本", () => {
  it.each(directions)("$side 手动刷新只保留未变化的项目，旧属性恢复也不重新勾选", async ({ side, dir, send }) => {
    await openWorkspace();
    const original = [
      entry("same"), entry("type"), entry("size"), entry("time"), entry("removed"), entry("link"),
      { ...entry("stamp"), stamp: "42000000001" }, { ...entry("lost"), stamp: "42000000002" },
      { ...entry("known"), modified: null },
    ];
    const refreshed = [
      entry("same"), { ...entry("type"), kind: "folder" as const }, { ...entry("size"), size: 17 },
      { ...entry("time"), modified: 43 }, entry("link", "link"),
      { ...entry("stamp"), stamp: "42000000009" }, entry("lost"), entry("known"),
    ];
    list.mockResolvedValueOnce({ ...dir, entries: original })
      .mockResolvedValueOnce({ ...dir, entries: refreshed }).mockResolvedValueOnce({ ...dir, entries: original });
    fireEvent.click(button(side + "刷新"));
    await screen.findByRole("option", { name: "removed" });
    fireEvent.click(screen.getByLabelText("全选" + side));
    expect(original.every((e) => checked(e.name))).toBe(true);
    fireEvent.click(button(side + "刷新"));
    await screen.findByText(/8 项已变化或移除/);
    expect(checked("same")).toBe(true);
    for (const item of refreshed.slice(1)) expect(checked(item.name)).toBe(false);
    expect(screen.queryByRole("option", { name: "removed" })).toBeNull();
    fireEvent.click(button("关闭" + side + "勾选提示"));
    fireEvent.click(button(side + "刷新"));
    await screen.findByRole("option", { name: "removed" });
    expect(original.filter((e) => checked(e.name)).map((e) => e.name)).toEqual(["same"]);
    expect(commands("sftp_transfer")).toHaveLength(0);
    fireEvent.click(button(send));
    await screen.findByText(/已完成 ·/);
    expect(commands("sftp_transfer").map(([, args]) => args.transfer.name)).toEqual(["same"]);
  });

  it.each(directions)("$side 接收后自动刷新时中止含变化项的拖放，保留其他勾选", async ({
    side, dir, to, incoming, receive,
  }) => {
    await openWorkspace();
    const original = invoke.getMockImplementation()!;
    let complete!: () => void;
    invoke.mockImplementation((name, args) => name === "sftp_transfer"
      ? new Promise((resolve) => {
          complete = () => resolve({ id: args.transfer.id, bytes: 9, total: 9, finished: 1, items: 1, scanning: false });
        }) : original(name, args));
    list.mockResolvedValueOnce({ ...dir, entries: [entry("same"), entry("changing")] })
      .mockResolvedValueOnce({ ...dir, entries: [entry("same"), entry("changing", "folder"), entry(incoming)] });
    fireEvent.click(button(side + "刷新"));
    await screen.findByRole("option", { name: "changing" });
    fireEvent.click(screen.getByLabelText("全选" + side));
    fireEvent.click(row(incoming));
    fireEvent.click(button(receive));
    await waitFor(() => expect(commands("sftp_transfer")).toHaveLength(1));
    const old = drag("same");
    fireEvent.dragOver(pane(to), old);
    expect(old.dataTransfer.dropEffect).toBe("copy");
    await act(async () => complete());
    await screen.findByText(/1 项已变化或移除/);
    expect(checked("same")).toBe(true);
    expect(checked("changing")).toBe(false);
    fireEvent.dragOver(pane(to), old);
    expect(old.dataTransfer.dropEffect).toBe("none");
    fireEvent.drop(pane(to), old);
    fireEvent.dragEnd(row("same"), old);
    expect(commands("sftp_transfer")).toHaveLength(1);
    const fresh = drag("same");
    fireEvent.drop(pane(to), fresh);
    fireEvent.dragEnd(row("same"), fresh);
    await waitFor(() => expect(commands("sftp_transfer")).toHaveLength(2));
    expect(commands("sftp_transfer").map(([, args]) => args.transfer.name)).toEqual([incoming, "same"]);
    await act(async () => complete());
  });

  it("来源变化导致仅有的勾选失效，同时清除 Shift 连选起点", async () => {
    await openWorkspace();
    fireEvent.click(row("one.bin"));
    list.mockResolvedValueOnce({ ...remote, entries: [entry("one.bin", "folder"), entry("two.bin")] });
    fireEvent.click(button("远程刷新"));
    await screen.findByText(/1 项已变化或移除/);
    expect(button("下载").disabled).toBe(true);
    fireEvent.click(row("two.bin"), { shiftKey: true });
    expect(checked("one.bin")).toBe(false);
    expect(checked("two.bin")).toBe(true);
    expect(commands("sftp_transfer")).toHaveLength(0);
  });

  it.each(["主动断开", "导航失败后断开", "传输掉线"])("%s 后重连至主目录，两栏均需重新选择", async (scenario) => {
    await openWorkspace();
    const denied = scenario === "导航失败后断开";
    const lost = scenario === "传输掉线";
    list.mockImplementation(async (q) => {
      if (q.path === "/blocked") throw Error("拒绝访问");
      return q.remote ? { ...remote, path: q.path ?? remote.path } : local;
    });
    fireEvent.click(row("upload.bin"));
    fireEvent.change(address("远程"), { target: { value: denied ? "/blocked" : "/other" } });
    fireEvent.submit(address("远程").closest("form")!);
    if (denied) {
      await screen.findByText(/拒绝访问/);
      expect(button("上传").disabled).toBe(true);
    } else {
      await waitFor(() => expect(address("远程").value).toBe("/other"));
      expect(button("上传").disabled).toBe(false);
    }
    expect(checked("upload.bin")).toBe(true);
    fireEvent.click(row(lost ? "two.bin" : "one.bin"));
    const old = denied ? null : drag("upload.bin");
    fireEvent.click(button(lost ? "下载" : "断开"));
    await screen.findByRole("button", { name: "重新连接" });
    expect(checked("upload.bin")).toBe(false);
    expect(within(pane("本地")).getByText(/已清空勾选/)).toBeTruthy();
    fireEvent.click(row("upload.bin"));
    fireEvent.keyDown(row("upload.bin"), { key: "a", ctrlKey: true });
    expect(checked("upload.bin")).toBe(false);
    fireEvent.click(button("重新连接"));
    await screen.findByText("已连接");
    await waitFor(() => expect(row("upload.bin").draggable).toBe(true));
    expect(address("远程").value).toBe(remote.path);
    expect(checked("upload.bin")).toBe(false);
    expect(checked("one.bin")).toBe(false);
    expect(checked("two.bin")).toBe(false);
    expect(button("上传").disabled).toBe(true);
    expect(button("下载").disabled).toBe(true);
    if (old) fireEvent.drop(pane("远程"), old);
    expect(commands("sftp_transfer")).toHaveLength(lost ? 1 : 0);
    fireEvent.click(row("upload.bin"));
    fireEvent.click(button("上传"));
    await screen.findByText(/已完成 ·/);
    const transfers = commands("sftp_transfer").map(([, args]) => args.transfer);
    expect(transfers.map((item) => item.name)).toEqual(lost ? ["two.bin", "upload.bin"] : ["upload.bin"]);
    expect(transfers.at(-1)?.remoteDir).toBe(remote.path);
    if (lost) expect(transfers[0].remoteDir).toBe("/other");
  });
});

describe("当前目录读取失败后不放行旧列表", () => {
  it.each([
    ["远程", "/inbox", "/inbox/", "upload.bin", "上传"],
    ["远程", "/inbox", "/inbox/./", "upload.bin", "上传"],
    ["远程", "/", "/.", "upload.bin", "上传"],
    ["本地", "D:\\test", "D:\\test\\", "one.bin", "下载"],
    ["本地", "D:\\test", "d:/test/.", "one.bin", "下载"],
    ["本地", "D:\\", "D:\\.", "one.bin", "下载"],
    ["本地", "\\\\server\\share\\", "\\\\server\\share", "one.bin", "下载"],
  ])("%s 等价路径 %s 与 %s 均要求成功刷新", async (side, displayed, alias, source, action) => {
    await openWorkspace();
    list.mockResolvedValueOnce({ ...(side === "本地" ? local : remote), path: displayed });
    fireEvent.change(address(side), { target: { value: displayed } });
    fireEvent.submit(address(side).closest("form")!);
    await waitFor(() => expect(button(side + "刷新").disabled).toBe(false));
    fireEvent.click(row(source));
    expect(button(action).disabled).toBe(false);
    list.mockRejectedValueOnce(Error("目录读取失败"));
    fireEvent.change(address(side), { target: { value: alias } });
    fireEvent.submit(address(side).closest("form")!);
    await screen.findByText(/目录读取失败/);
    expect(screen.queryByRole("button", { name: "仍使用原目录" })).toBeNull();
    expect(button(action).disabled).toBe(true);
    expect(row(source).draggable).toBe(false);
    fireEvent.click(button(action));
    expect(commands("sftp_transfer")).toHaveLength(0);
    fireEvent.click(button("前往" + side + "目录"));
    await waitFor(() => expect(button(action).disabled).toBe(false));
    expect(list.mock.calls.slice(-2).map(([q]) => q.path)).toEqual([alias, displayed]);
  });

  it.each(["/INBOX", "/inbox/link/.."])("远程路径 %s 不应被归为原目录", async (path) => {
    await openWorkspace();
    list.mockRejectedValueOnce(Error("另一目录读取失败"));
    fireEvent.change(address("远程"), { target: { value: path } });
    fireEvent.submit(address("远程").closest("form")!);
    await screen.findByText(/另一目录读取失败/);
    expect(button("仍使用原目录").disabled).toBe(false);
  });

  it.each([
    ["本地", "upload.bin", "上传"],
    ["远程", "upload.bin", "上传"],
    ["本地", "one.bin", "下载"],
    ["远程", "one.bin", "下载"],
  ])("%s刷新失败时，保留显示但阻止用 %s 执行%s", async (side, source, action) => {
    await openWorkspace();
    const directory = side === "本地" ? local : remote;
    const alternate = side === "本地" ? "D:\\unreadable" : "/unreadable";
    list.mockRejectedValueOnce(new Error("当前目录不可读"))
      .mockRejectedValueOnce(new Error("其他目录也不可读"));
    fireEvent.click(row(source));
    fireEvent.click(button(side + "刷新"));
    await screen.findByText(/当前目录不可读/);
    expect(screen.queryByRole("button", { name: "仍使用原目录" })).toBeNull();
    expect(button(action).disabled).toBe(true);
    expect(row(source).draggable).toBe(false);
    fireEvent.click(button(action));
    fireEvent.change(address(side), { target: { value: alternate } });
    fireEvent.submit(address(side).closest("form")!);
    await screen.findByText(/其他目录也不可读/);
    expect(screen.queryByRole("button", { name: "仍使用原目录" })).toBeNull();
    expect(button(action).disabled).toBe(true);
    fireEvent.click(button(action));
    expect(commands("sftp_transfer")).toHaveLength(0);
    fireEvent.click(button(side + "主目录"));
    await waitFor(() => expect(button(action).disabled).toBe(false));
    expect(address(side).value).toBe(directory.path);
    expect(list.mock.calls.slice(-3).map(([q]) => q.path)).toEqual([directory.path, alternate, null]);
    expect(commands("sftp_transfer")).toHaveLength(0);
  });

  it("当前目录和其他目录都读取失败后可用前往重读原路径，成功前不派发", async () => {
    await openWorkspace();
    fireEvent.click(row("upload.bin"));
    list.mockRejectedValueOnce(new Error("当前目录不可读"))
      .mockRejectedValueOnce(new Error("其他目录不可读"))
      .mockRejectedValueOnce(new Error("原路径仍不可读"));
    fireEvent.click(button("远程刷新"));
    await screen.findByText(/当前目录不可读/);
    fireEvent.change(address("远程"), { target: { value: "/other" } });
    fireEvent.submit(address("远程").closest("form")!);
    await screen.findByText(/其他目录不可读/);
    expect(address("远程").value).toBe(remote.path);
    expect(button("上传").disabled).toBe(true);
    fireEvent.click(button("前往远程目录"));
    await screen.findByText(/原路径仍不可读/);
    expect(button("上传").disabled).toBe(true);
    fireEvent.click(button("前往远程目录"));
    await waitFor(() => expect(button("上传").disabled).toBe(false));
    expect(list.mock.calls.slice(-3).map(([q]) => q.path)).toEqual(["/other", remote.path, remote.path]);
    expect(commands("sftp_transfer")).toHaveLength(0);
  });

  it("刷新失败后原路径重新读取时，类型变化仍撤销原勾选", async () => {
    await openWorkspace();
    fireEvent.click(row("upload.bin"));
    list.mockRejectedValueOnce(new Error("刷新失败"))
      .mockResolvedValueOnce({ ...local, entries: [entry("upload.bin", "folder")] });
    fireEvent.click(button("本地刷新"));
    await screen.findByText(/刷新失败/);
    expect(button("上传").disabled).toBe(true);
    fireEvent.click(button("本地刷新"));
    await screen.findByText(/已取消相应勾选/);
    expect(button("上传").disabled).toBe(true);
    expect(row("upload.bin").getAttribute("aria-selected")).toBe("false");
    expect(commands("sftp_transfer")).toHaveLength(0);
  });
});
