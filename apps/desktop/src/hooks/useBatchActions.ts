import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Snapshot, Tunnel } from "../types";

type BatchCommand = "start_tunnel" | "stop_tunnel";

export function useBatchActions(loadData: () => Promise<void>, actionLock: React.RefObject<boolean>) {
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const cancel = useRef(false);
  const [cancelRequested, setCancelRequested] = useState(false);
  const [progress, setProgress] = useState({ done: 0, total: 0 });
  const [retry, setRetry] = useState<{ command: BatchCommand; items: Tunnel[] } | null>(null);
  const [result, setResult] = useState("");

  const run = async (command: BatchCommand, items: Tunnel[]) => {
    if (lock.current || !items.length) return;
    if (actionLock.current) {
      setResult("其他操作进行中，请稍后再试");
      return;
    }
    lock.current = true;
    cancel.current = false;
    setCancelRequested(false);
    setBusy(true);
    setProgress({ done: 0, total: items.length });
    setResult("正在读取最新状态...");
    let succeeded = 0;
    let skipped = 0;
    const failures: string[] = [];
    const failedItems: Tunnel[] = [];
    try {
      const latest = await invoke<Snapshot>("get_snapshot");
      setRetry(null);
      for (const selected of items) {
        if (cancel.current) break;
        const tunnel = latest.config.tunnels.find((item) => item.id === selected.id);
        const host = latest.config.hosts.find((item) => item.id === tunnel?.host_id);
        const state = tunnel ? latest.statuses[tunnel.name]?.state ?? "stopped" : "stopped";
        const shouldSkip = !tunnel || (command === "start_tunnel"
          ? !tunnel.enabled || !host?.enabled || state === "running" || state === "starting" || state === "reconnecting"
          : state === "stopped");
        if (shouldSkip) {
          skipped += 1;
          setProgress({ done: succeeded + skipped + failures.length, total: items.length });
          continue;
        }
        setResult(`正在${command === "start_tunnel" ? "启动" : "停止"}：${tunnel.name}`);
        try {
          await invoke(command, { name: tunnel.name });
          succeeded += 1;
        } catch (error) {
          failures.push(`${tunnel.name}: ${String(error)}`);
          failedItems.push(tunnel);
        }
        setProgress({ done: succeeded + skipped + failures.length, total: items.length });
      }
      const remaining = items.length - succeeded - skipped - failures.length;
      setRetry(failedItems.length ? { command, items: failedItems } : null);
      setResult(`批量操作${remaining ? "已取消" : "完成"}：成功 ${succeeded}，跳过 ${skipped}，失败 ${failures.length}${remaining ? `，未执行 ${remaining}` : ""}${failures.length ? `\n${failures.join("\n")}` : ""}`);
    } catch (error) {
      setResult(`批量操作未执行：${String(error)}`);
    } finally {
      lock.current = false;
      setBusy(false);
      void loadData();
    }
  };

  return {
    selectedIds, setSelectedIds, busy, lock, cancelRequested, progress, retry, result, run,
    requestCancel: () => { cancel.current = true; setCancelRequested(true); },
    reset: () => {
      setSelectedIds([]); setRetry(null); setResult(""); setProgress({ done: 0, total: 0 });
      cancel.current = false; setCancelRequested(false);
    },
  };
}
