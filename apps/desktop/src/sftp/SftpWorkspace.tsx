import { useEffect, useRef, useState, type DragEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Host, Snapshot } from "../types";
import { FilePane } from "./FilePane";
import { Icon } from "./Icons";
import { TransferQueue } from "./TransferQueue";
import { selectors, type Drag, type Entry, type Side, type Target } from "./model";
import { useFiles } from "./useFiles";
import { useQueue } from "./useQueue";
import "./workspace.css";
import "./panes.css";

type Workspace = {
  target: Target;
  route: string;
  stale: boolean;
  unavailable: boolean;
  interruption: number;
};

function routeIdentity(hosts: Host[], id: string) {
  const host = hosts.find((item) => item.id === id);
  const jump = hosts.find((item) => item.id === host?.jump_host_id);
  return JSON.stringify([host, jump]);
}

export function useSftpTarget() {
  const [workspace, set] = useState<Workspace | null>(null);
  function openWorkspace(snapshot: Snapshot, host: Host) {
    if (!snapshot.path || snapshot.configGeneration === undefined) return;
    const hosts = snapshot.config.hosts;
    const jump = hosts.find((item) => item.id === host.jump_host_id);
    const target: Target = {
      id: host.id, name: host.name, jump: jump?.name,
      address: `${host.username}@${host.hostname}:${host.port}`,
      expectedPath: snapshot.path, expectedGeneration: snapshot.configGeneration, epoch: snapshot.configEpoch,
    };
    set({ target, route: routeIdentity(hosts, host.id), stale: false, unavailable: false, interruption: 0 });
  }

  function observeSnapshot(snapshot?: Snapshot) {
    set((current) => {
      if (!current || current.stale) return current;
      if (!snapshot) {
        // Keep the interruption even when React batches a failure and its successful retry.
        return current.unavailable ? current : { ...current, unavailable: true, interruption: current.interruption + 1 };
      }
      const { target } = current;
      if (target.expectedPath !== snapshot.path || target.expectedGeneration !== snapshot.configGeneration
        || target.epoch !== snapshot.configEpoch || current.route !== routeIdentity(snapshot.config.hosts, target.id)) {
        return { ...current, stale: true };
      }
      return current.unavailable ? { ...current, unavailable: false } : current;
    });
  }
  return { workspace, openWorkspace, observeSnapshot, closeWorkspace: () => set(null) };
}

type Props = {
  target: Target;
  stale: boolean;
  unavailable?: boolean;
  interruption?: number;
  dark: boolean;
  toggleTheme: () => void;
  back: (warning?: string) => void;
};

const phaseText = { restricted: "请选择目录", connecting: "连接中", online: "已连接", offline: "已断开", failed: "连接失败" };
const mime = "application/x-ssh-forward-selection";
type Client = "SSH" | "SFTP";

export function SftpWorkspace({
  target, stale: changed, unavailable = false, interruption = 0, dark, toggleTheme, back,
}: Props) {
  const [expired, setExpired] = useState(false);
  const [accepted, setAccepted] = useState(0);
  const paused = unavailable || interruption !== accepted;
  const files = useFiles(target, changed || expired, paused);
  const stale = changed || expired || files.rejected;
  useEffect(() => { if (stale) setExpired(true); }, [stale]);
  const { sessionId, local, remote, phase, error } = files;
  const blocked = stale || paused;
  const queue = useQueue(files, blocked);
  const [showHidden, setShowHidden] = useState(false);
  const [prompt, setPrompt] = useState<"back" | "disconnect" | null>(null);
  const [leaving, setLeaving] = useState(false);
  const [opening, setOpening] = useState<Client | null>(null);
  const [over, setOver] = useState<Side | null>(null);
  const drag = useRef<Drag | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const online = phase === "online" && !blocked;
  const restricted = phase === "restricted" && !blocked;
  const canClose = online || restricted || (phase === "connecting" && !blocked);
  const canReconnect = !stale && !unavailable && !queue.busy && !leaving;
  function reconnect() {
    if (!canReconnect) return;
    setAccepted(interruption);
    files.reconnect();
  }
  const warning = queue.warning ? "「" + target.name + "」" + target.address + "\n" + queue.warning : "";
  const ready = online && !!local.listing && !!remote.listing && !local.loading && !remote.loading
    && !local.failedPath && !remote.failedPath && local.draft === null && remote.draft === null && !leaving;
  const localDir = local.listing?.path ?? "";
  const remoteDir = remote.listing?.path ?? "";
  const route = target.address + (target.jump ? " · 经 " + target.jump : "");

  const hasPending = queue.unresolved > 0 || queue.paused > 0;
  const confirmLeave = prompt === "back" && !queue.busy && hasPending;
  const promptTitle = confirmLeave ? "还有任务待处理" : !queue.busy ? "传输已结束"
    : queue.refreshing ? "正在刷新接收目录" : queue.saving ? "正在确认保存结果" : "还有文件正在传输";

  function exit(mode: "back" | "disconnect") {
    if (leaving) return;
    if (queue.busy || (mode === "back" && hasPending)) {
      setPrompt(mode);
      return;
    }
    if (mode === "back") back(warning || undefined);
    else files.disconnect();
  }

  useEffect(() => {
    if (prompt && !leaving && !dialog.current?.open) dialog.current?.showModal?.();
    if (leaving && prompt && !queue.busy) {
      setLeaving(false);
      // A cancellation can race the final rename. Offer recovery before unmounting.
      if (confirmLeave) return;
      setPrompt(null);
      if (prompt === "back") back(warning || undefined);
      else files.disconnect();
    }
  }, [prompt, queue.busy, leaving, back, files.disconnect, warning, confirmLeave]);

  async function openConsole(client: Client) {
    if (opening || blocked || leaving) return;
    setOpening(client);
    queue.setNotice("");
    try {
      const message = await invoke<string>(
        client === "SSH" ? "open_host_ssh" : "open_host_sftp", selectors(target),
      );
      queue.setNotice(message);
    } catch (reason) {
      queue.setNotice(`${client} 命令行打开失败，${String(reason)}`);
    } finally {
      setOpening(null);
    }
  }

  function resetDrag() {
    drag.current = null;
    setOver(null);
  }

  function pane(side: Side) {
    const isRemote = side === "remote";
    const capture = (entries: Entry[]): Drag => ({ side, entries, sessionId, localDir, remoteDir });
    const valid = (d: Drag | null): d is Drag => !!d && ready && d.side !== side && d.sessionId === sessionId
      && d.localDir === localDir && d.remoteDir === remoteDir;
    const handleOver = (e: DragEvent) => {
      e.preventDefault();
      const allowed = valid(drag.current);
      e.dataTransfer.dropEffect = allowed ? "copy" : "none";
      setOver(allowed ? side : null);
    };

    return <FilePane side={side} title={isRemote ? target.name : "这台电脑"} sessionId={sessionId}
      dir={files[side]} showHidden={showHidden} ready={ready} blocked={isRemote && !online && !restricted}
      fallback={isRemote && !online && !restricted && <div className="fm-empty fm-connection">
        {phase === "connecting" && !blocked ? <><i className="fm-spinner" /><strong>正在连接 {target.name}</strong>
          <small>{target.jump ? "经 " + target.jump + " 建立 SFTP 会话" : "正在建立 SFTP 会话"}</small></>
          : <><Icon name={error ? "alert" : "server"} size={30} />
            <strong>{stale ? "配置已变化" : unavailable ? "暂时无法验证配置"
              : paused ? "配置已恢复读取" : phaseText[phase]}</strong>
            {stale ? <span role="alert">服务器配置已变化，请返回服务器列表重新打开。</span>
              : paused ? <span role="status">{unavailable ? "已断开连接并暂停队列，正在等待配置恢复。"
                : "请手动重新连接以验证原配置。队列不会自动继续。"}</span>
              : error && <span role="alert">{error}</span>}
            {stale ? <button onClick={() => exit("back")}>返回服务器列表</button>
              : <button disabled={!canReconnect} onClick={reconnect}>重新连接</button>}
          </>}
      </div> || undefined}
      dropping={over === side} send={(entries) => { if (ready) queue.enqueue(capture(entries)); }}
      start={(e, entries) => {
        if (!ready || !entries.length) { e.preventDefault(); return; }
        drag.current = capture(entries);
        e.dataTransfer.effectAllowed = "copy";
        e.dataTransfer.setData(mime, side);
      }}
      end={resetDrag} over={handleOver} leave={() => setOver(null)}
      drop={(e) => {
        e.preventDefault();
        const data = drag.current;
        resetDrag();
        if (valid(data) && e.dataTransfer.getData(mime) === data.side) queue.enqueue(data);
      }} />;
  }

  return <main className="fm" aria-label="SFTP 文件管理" onDragOver={(e) => e.preventDefault()}
    onDrop={(e) => { e.preventDefault(); resetDrag(); }}>
    <div className="fm-header">
      <button className="fm-back" title="返回" aria-label="返回" onClick={() => exit("back")}>
        <Icon name="back" size={19} />
      </button>
      <div className="fm-heading">
        <div><h1>SFTP 文件管理</h1><span className={"fm-state " + phase}>
          <i />{phaseText[phase]}</span></div>
        <div className="fm-truncate fm-route" title={route}>{route}</div>
      </div>
      <div className="fm-actions">
        <button title={showHidden ? "不显示以点开头的文件" : "显示以点开头的文件"} aria-pressed={showHidden}
          onClick={() => setShowHidden(!showHidden)}><Icon name={showHidden ? "eye" : "hide"} />隐藏项</button>
        <div className="fm-consoles" role="group" aria-label="独立命令行">
          <button title={`通过 SSH 登录「${target.name}」，在远程主机执行命令`}
            disabled={blocked || leaving || !!opening} aria-busy={opening === "SSH"}
            onClick={() => void openConsole("SSH")}><Icon name="terminal" />SSH 命令行</button>
          <button title={`打开「${target.name}」的 SFTP 交互客户端，使用 get、put 传输文件`}
            disabled={blocked || leaving || !!opening} aria-busy={opening === "SFTP"}
            onClick={() => void openConsole("SFTP")}><Icon name="transfer" />SFTP 命令行</button>
        </div>
        {canClose ? <button onClick={() => exit("disconnect")} disabled={leaving || !sessionId}>
          <Icon name="power" />断开</button> : <button disabled={!canReconnect} onClick={reconnect}>
          <Icon name="refresh" />连接</button>}
        <button className="fm-theme" title={dark ? "日间模式" : "夜间模式"} onClick={toggleTheme}>
          <Icon name={dark ? "sun" : "moon"} />
        </button>
      </div>
    </div>
    {(queue.notice || leaving) && <div className="fm-notice" role="status">
      {leaving ? "正在等待任务结束并确认保存结果…" : queue.notice}
      {!leaving && <button aria-label="关闭提示" onClick={() => queue.setNotice("")}><Icon name="close" /></button>}
    </div>}
    {queue.reminder && !leaving && <div role="alert" className="fm-notice fm-remnants">
      <span>临时项目清理未确认，请检查后再处理。{queue.reminder}</span>
      <button aria-label="确认已知清理提示" onClick={queue.acknowledge}><Icon name="close" /></button>
    </div>}
    <div className="fm-panes">{pane("local")}{pane("remote")}</div>
    <TransferQueue queue={queue} online={online && !leaving} />
    {prompt && !leaving && <dialog ref={dialog} className="fm-prompt fm-exit-prompt" aria-label={promptTitle}
      onCancel={() => setPrompt(null)} open={typeof HTMLDialogElement === "undefined" || !HTMLDialogElement.prototype.showModal}>
      <strong>{promptTitle}</strong>
      {confirmLeave ? <>
        <p>待核对 {queue.unresolved} 项，待恢复 {queue.paused} 项。离开后队列将被清空，无法从这里继续核对或恢复。已保存的文件会保留。</p>
        <p className="fm-exit-details">{queue.warning}</p>
      </> : queue.busy && <p>{queue.refreshing
        ? "停止等待会保留原回执，并取消后续排队任务。"
        : queue.saving ? "当前文件已提交，请等待结果。继续将取消后续排队任务。"
        : "继续将请求取消当前传输和等待中的任务。已保存的文件会保留。"}</p>}
      <div>
        <button autoFocus onClick={() => setPrompt(null)}>{queue.refreshing ? "继续等待" : queue.busy ? "继续传输" : "留在此页"}</button>
        <button className="fm-danger" onClick={() => {
          if (queue.busy) {
            queue.cancel();
            setLeaving(true);
          } else {
            setPrompt(null);
            if (prompt === "back") back(warning || undefined);
            else files.disconnect();
          }
        }}>
          {!queue.busy ? (prompt === "back" ? "确认离开" : "确认断开")
            : queue.refreshing ? (prompt === "back" ? "停止等待并返回" : "停止等待并断开")
            : queue.saving ? (prompt === "back" ? "等待结果并返回" : "等待结果并断开")
              : (prompt === "back" ? "取消传输并返回" : "取消传输并断开")}
        </button>
      </div>
    </dialog>}
  </main>;
}

export function SftpWarning({ details, close }: { details: string; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => { ref.current?.showModal?.(); }, []);
  return <dialog ref={ref} className="fm-prompt fm-return-warning" aria-label="请核对文件传输结果"
    onCancel={close} open={typeof HTMLDialogElement === "undefined" || !HTMLDialogElement.prototype.showModal}>
    <strong>请核对文件传输结果</strong>
    <p>{details}</p>
    <p>尚未传输的项目需重新选择。请到原目录核对文件内容。查看临时项目时请显示隐藏项，确认来源后再处理。</p>
    <div><button autoFocus onClick={close}>我知道了</button></div>
  </dialog>;
}
