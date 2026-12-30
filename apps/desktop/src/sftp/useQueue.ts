import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  committing, destination, pending, regular, requestId, targetPath, type Drag, type Entry, type Progress,
  type Request, type Side, type Status, type Task,
} from "./model";
import type { useFiles } from "./useFiles";

type Files = ReturnType<typeof useFiles>;
type Failure = {
  code: "failed" | "changed" | "uncertain" | "cancelled" | "missing" | "not_started";
  message: string;
  disconnected?: boolean;
  receipt?: string;
  temporary?: string;
};
type Confirmation = { task: Task; sessionId: string } & (
  | { kind: "check" }
  | { kind: "transfer"; version: Entry; reason: string }
);
const stopped = "已停止等待接收目录刷新，保留原回执，请再次核对。";
const limit = 500;
const capacityError = "队列一次最多容纳 500 个项目，请分批传输。";

function failure(error: unknown): Failure {
  if (error && typeof error === "object" && "code" in error && "message" in error) return error as Failure;
  const message = String(error);
  return { message, code: message === "传输已取消" ? "cancelled" : "failed" };
}

function pause(task: Task): Task {
  if (task.state !== "queued") return task;
  return { ...task, state: task.receipt ? "uncertain" : "paused" };
}

function confirmReason(task: Task, entry: Entry) {
  const old = task.request;
  const fields = [];
  if (entry.size !== old.size) fields.push("大小");
  if (entry.modified !== old.modified || entry.stamp !== old.stamp) fields.push("修改时间");
  if (fields.length) return "源项目的" + fields.join("和") + "已变化。";
  if (task.changed) return "上次传输时源内容发生了变化。";
  if (entry.kind === "folder") return "目录内的文件可能已变化，将重新读取所有子项。";
  // A timestamp can be preserved when a file is replaced, even at nanosecond precision.
  return "仅凭文件大小和修改时间，无法确认内容与原记录一致。";
}

function ready(dir: Files["local"]) {
  return !!dir.listing && !dir.loading && !dir.failedPath && dir.draft === null;
}

export function useQueue(files: Files, stale = false) {
  const { sessionId, phase } = files;
  const [tasks, set] = useState<Task[]>([]);
  const current = useRef(files);
  current.current = files;
  const active = useRef("");
  const refreshing = useRef<{ id: string; stop: (reason: string) => void } | null>(null);
  const changed = useRef(new Map<string, { side: Side; id: string; path: string }>());
  const [notice, setNotice] = useState("");
  const [confirmation, confirm] = useState<Confirmation | null>(null);
  const [remnants, remember] = useState<string[]>([]);
  const [dismissed, setDismissed] = useState(0);
  const localEntries = files.local.listing?.entries;
  const remoteEntries = files.remote.listing?.entries;
  const localNames = useMemo(() => new Set(localEntries?.map((e) => e.name)), [localEntries]);
  const remoteNames = useMemo(() => new Set(remoteEntries?.map((e) => e.name)), [remoteEntries]);
  const running = tasks.find((task) => task.state === "running");
  const next = tasks.find((task) => task.state === "queued");
  const busy = Boolean(running || next);
  const online = phase === "online" && !stale;
  const saving = !!running && committing(running);

  function markChanged(request: Request, id: string) {
    const side = request.upload ? "remote" : "local";
    const path = destination(request);
    changed.current.set(JSON.stringify([id, side, path]), { side, path, id });
  }

  function rememberTemporary(request: Request, name: string) {
    const item = request.name + " · " + targetPath(request, name);
    remember((old) => old.includes(item) ? old : [...old, item]);
  }

  function temporaryLabel(task: Task) {
    const { request, temporary, temporaryAfter } = task;
    const dir = request.upload ? files.remote : files.local;
    // Only a successful read started after this task finished is evidence.
    // A name in the listing does not establish ownership or safe deletion.
    if (!temporary || task.receipt || temporaryAfter === undefined || dir.listedAt === undefined
      || dir.listedAt <= temporaryAfter || dir.listing?.path !== destination(request)
      || dir.failedPath || dir.loading || (request.upload && !online)) return "可能的临时项";
    const names = request.upload ? remoteNames : localNames;
    return names.has(temporary) ? "临时项 · 列表中可见" : "临时项 · 列表中未见";
  }

  function patch(id: string, props: Partial<Task>) {
    set((list) => list.map((task) => task.request.id === id ? { ...task, ...props } : task));
  }

  useEffect(() => {
    if (!online) {
      refreshing.current?.stop("连接已中断，请重连后再次核对。");
      set((list) => list.map(pause));
      confirm(null);
      return;
    }
    // Cancellation may have raced the successful backend reply.
    if (running?.refreshing && running.cancelling) refreshing.current?.stop(stopped);
    if (!sessionId || !next || running || active.current) return;
    const { request, receipt } = next;
    const { id } = request;
    const directory = request.upload ? files.remote : files.local;
    const path = destination(request);
    const checkedHere = receipt && ready(directory) && directory.listing?.path === path;
    active.current = id;
    patch(id, { state: "running", started: Date.now() });
    const work = receipt
      ? invoke<Progress>("sftp_check_transfer", {
          sessionId, transfer: request, receipt, temporary: next.temporary ?? null,
        })
      : invoke<Progress>("sftp_transfer", { sessionId, transfer: request });
    // Release the worker before publishing the terminal state. An effect may
    // already have observed the next task by the time a later finally runs.
    void work.then(async (progress) => {
      const view = current.current;
      const dir = request.upload ? view.remote : view.local;
      const temporaryAfter = dir.serial.current;
      const retain = (error: string) => {
        active.current = "";
        patch(id, { state: "uncertain", refreshing: false, cancelling: false, missing: false, error });
      };
      if (receipt && (view.sessionId !== sessionId || view.phase !== "online")) {
        retain("连接已中断，请重连后再次核对。");
        return;
      }
      // A failed navigation followed by keeping the previous directory advances
      // the operation serial but does not change the accepted destination.
      // The relevant evidence is a fresh read of that destination, even if the
      // preceding listing did not yet contain the file.
      if (receipt && dir.path.current === path && (checkedHere || ready(dir) || dir.reading.current || dir.loading)) {
        if (!ready(dir) || dir.reading.current || dir.unverified || dir.listing?.path !== path) {
          retain("接收目录正在切换或尚未重新读取，请再次核对。");
          return;
        }
        const read = temporaryAfter + 1;
        const wait = { id, stop(reason: string) {
          refreshing.current = null;
          dir.stopRead(read);
          retain(reason);
        } };
        refreshing.current = wait;
        patch(id, { refreshing: true });
        const listing = await dir.load(request.upload ? sessionId : null, path);
        if (refreshing.current !== wait) return;
        const sameRead = () => dir.serial.current === read && current.current.sessionId === sessionId
          && current.current.phase === "online";
        // A permission error can coexist with a successful read of the file.
        // A transport failure can precede the next session poll, so check now
        // and keep the stop-wait token until this reply has been accepted.
        if (!listing && request.upload && sameRead()) {
          const connected = await invoke<Status>("sftp_status", { sessionId })
            .then((status) => status?.connected === true, () => false);
          if (refreshing.current !== wait) return;
          if (!connected && sameRead()) {
            refreshing.current = null;
            retain("无法确认远程连接状态，请重连后再次核对。");
            current.current.disconnect("接收目录刷新失败，无法确认连接状态，请重新连接。");
            return;
          }
        }
        refreshing.current = null;
        if (!sameRead() || (listing && listing.path !== path)) {
          retain("接收目录或会话已变化，请确认原路径后再次核对。");
          return;
        }
        // A parent may be unreadable while an exact, authorized read succeeds.
        if (listing) {
          const entry = listing.entries.find((e) => e.name === request.name);
          if (!entry || entry.kind !== request.kind || (entry.kind === "file"
            && entry.size !== null && entry.size !== (request.size ?? progress.bytes))) {
            retain("核对后刷新目录发现目标已消失或发生变化，请再次核对。");
            return;
          }
        }
      } else if (!receipt) {
        markChanged(request, sessionId);
      }
      active.current = "";
      if (progress.temporary) rememberTemporary(request, progress.temporary);
      patch(id, { state: "done", progress, checked: !!receipt, cancelling: false, refreshing: false,
        receipt: undefined, temporary: progress.temporary ?? undefined, temporaryAfter,
        error: undefined, missing: false });
    }, (error) => {
      active.current = "";
      const problem = failure(error);
      // A failed read, including NotFound, says nothing about a later read.
      // Preserve both parts of the original scope for every subsequent check.
      const proof = receipt ?? problem.receipt;
      const temporary = receipt ? next.temporary : problem.temporary;
      const missing = !!receipt && (problem.code === "missing" || (problem.code === "cancelled" && next.missing));
      const temporaryAfter = directory.serial.current;
      if (temporary && !proof) rememberTemporary(request, temporary);
      // A published file may already be visible even if final verification failed.
      if (problem.code === "uncertain" || (temporary && !proof)) markChanged(request, sessionId);
      // Stop dispatching in the same update that ends the task, even if a
      // fast failure arrives before the first status poll.
      set((list) => list.map((task): Task => {
        if (task.request.id !== id) return problem.disconnected ? pause(task) : task;
        // Disconnection alone says nothing about writes already made by the worker.
        if (problem.code === "not_started" && problem.disconnected === true && !proof && !temporary) {
          return { request: task.request, state: "paused" };
        }
        return { ...task, cancelling: false, receipt: proof, temporary, temporaryAfter, missing,
          state: proof ? "uncertain" : problem.code === "cancelled" ? "cancelled" : "error",
          error: receipt && problem.code === "cancelled" ? "已取消核对" : problem.message,
          changed: problem.code === "changed" };
      }));
      if (problem.disconnected && current.current.sessionId === sessionId) {
        current.current.disconnect("连接已断开。请重新连接，核对结果后手动恢复任务。");
      }
    });
  }, [online, next, running, sessionId]);

  useEffect(() => {
    if (busy) return;
    for (const [key, target] of changed.current) {
      if (files.refreshDestination(target.side, target.path, target.id)) changed.current.delete(key);
    }
  }, [busy, files]);

  // The backend job is gone during the directory read. Only poll the session.
  const runningId = running?.refreshing ? undefined : running?.request.id;
  const cancelling = running?.cancelling && !saving;
  useEffect(() => {
    if (!sessionId || (!online && phase !== "restricted")) return;
    let disposed = false;
    let timer = 0;
    let sentCancel = false;
    const poll = async () => {
      try {
        if (cancelling && !sentCancel && runningId) {
          sentCancel = await invoke<boolean>("sftp_cancel", { sessionId, jobId: runningId });
        }
        const status = await invoke<Status>("sftp_status", { sessionId });
        if (disposed || current.current.sessionId !== sessionId) return;
        if (!status.connected) {
          current.current.disconnect("连接已断开，请重新连接后再传输。");
          return;
        }
        const progress = status.progress;
        if (progress && progress.id === runningId && active.current === runningId) {
          const elapsed = Date.now() - (running?.started ?? Date.now());
          patch(runningId, { progress, rate: elapsed > 0 ? progress.bytes * 1000 / elapsed : 0 });
        }
      } catch (error) {
        if (!disposed && current.current.sessionId === sessionId) current.current.disconnect(String(error));
        return;
      }
      if (!disposed) timer = window.setTimeout(poll, runningId ? 250 : 3000);
    };
    timer = window.setTimeout(poll, cancelling ? 0 : runningId ? 120 : 3000);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [sessionId, online, phase, runningId, cancelling, running?.started]);

  function enqueue(drag: Drag) {
    if (!online || sessionId !== drag.sessionId) return;
    const { localDir, remoteDir, side } = drag;
    const added: Task[] = drag.entries.map((entry) => ({
      request: { ...entry, id: requestId(), localDir, remoteDir, upload: side === "local" },
      state: "queued",
    }));
    if (added.length + tasks.filter(pending).length > limit) {
      setNotice(capacityError);
      return;
    }
    setNotice("");
    set((list) => [...list, ...added]);
  }

  function cancel(id?: string) {
    const wait = refreshing.current;
    if (wait && (!id || id === wait.id)) wait.stop(stopped);
    set((list) => list.map((task) => {
      if (id && task.request.id !== id) return task;
      if (task.state === "queued") return { ...task, state: task.receipt ? "uncertain" : "cancelled" };
      if (task.state === "running" && !committing(task)) return { ...task, cancelling: true };
      return task;
    }));
  }

  function abandon(id: string) {
    set((list) => list.filter((task) => task.request.id !== id || task.state !== "paused" || !!task.receipt));
  }

  function requeue(task: Task, fresh: Task) {
    if (!tasks.includes(task)) return;
    if (tasks.filter(pending).length >= limit) {
      setNotice(capacityError);
      return;
    }
    if (task.receipt && !fresh.receipt && task.temporary) rememberTemporary(task.request, task.temporary);
    setNotice("");
    set((list) => list.includes(task) ? [...list.filter((item) => item !== task), fresh] : list);
  }

  function canCheck(task: Task) {
    return online && !!sessionId && task.state === "uncertain" && !!task.receipt;
  }

  function check(task: Task, approved = false) {
    if (!canCheck(task)) return;
    const { request, receipt, temporary, missing, error } = task;
    const target = request.upload ? files.remote : files.local;
    // An authorized session can inspect the exact object named by the receipt
    // without enumerating its parent or reopening the source.
    if (!approved && (!ready(target) || target.listing?.path !== destination(request))) {
      confirm({ kind: "check", task, sessionId });
      return;
    }
    requeue(task, { state: "queued", request: { ...request, id: requestId() }, receipt, temporary, missing, error });
  }

  function canRetry(task: Task) {
    if (!online || !sessionId || pending(task) || task.state === "done") return false;
    if (task.receipt && !task.missing) return false;
    return ready(files.local) && ready(files.remote);
  }

  function retry(task: Task, approved?: Entry) {
    if (!canRetry(task)) return;
    const { request } = task;
    const { local, remote } = files;
    if (request.localDir !== local.listing?.path || request.remoteDir !== remote.listing?.path) {
      setNotice("两侧目录已切换。请回到原目录后重试，或在当前目录重新选择文件。");
      return;
    }
    const listing = request.upload ? local.listing : remote.listing;
    const entry = listing?.entries.find((e) => e.name === request.name);
    if (!entry || !regular(entry) || entry.kind !== request.kind) {
      setNotice("源项目不存在或类型已变化。请刷新后重新选择。");
      return;
    }
    if (approved !== entry) {
      const reason = approved ? "源目录已刷新，请重新确认。" : confirmReason(task, entry);
      confirm({ kind: "transfer", task, sessionId, version: entry, reason });
      return;
    }
    const replacement = {
      ...request, id: requestId(), size: entry.size, modified: entry.modified, stamp: entry.stamp,
    };
    requeue(task, { state: "queued", request: replacement });
  }

  function approve() {
    confirm(null);
    if (!confirmation || confirmation.sessionId !== sessionId || !tasks.includes(confirmation.task)) return;
    if (confirmation.kind === "check") check(confirmation.task, true);
    else retry(confirmation.task, confirmation.version);
  }

  const unresolved = tasks.filter((t) => t.receipt).map(({ request, temporary }) =>
    "结果待核对 · " + targetPath(request)
    + (temporary ? "\n可能的临时项 · " + targetPath(request, temporary) : ""));
  const paused = tasks.filter((t) => t.state === "paused");
  const warning = [
    ...remnants.map((path) => "未确认清理 · " + path),
    ...unresolved,
    ...paused.map(({ request }) => "尚未传输 · " + targetPath(request)),
  ].join("\n");

  return { tasks, busy, saving, refreshing: running?.refreshing, enqueue, cancel, abandon, check, canCheck, retry, canRetry,
    confirmation, approve, dismiss: () => confirm(null),
    paused: paused.length, unresolved: unresolved.length,
    clear: () => set((list) => list.filter((t) => pending(t) || !!t.receipt || t.state === "paused")),
    warning, notice, setNotice, temporaryLabel,
    reminder: remnants.slice(dismissed).join("\n"), acknowledge: () => setDismissed(remnants.length) };
}
