import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { ActiveInstance, Snapshot, Tunnel } from "../types";

type BatchCommand = "start_tunnel" | "stop_tunnel";

// 按服务器分主机限流：同主机并发不超过 3，防止触发 sshd MaxStartups；跨主机总并发上限 6。
export const MAX_HOST_CONCURRENCY = 3;
export const MAX_GLOBAL_CONCURRENCY = 6;
export const BATCH_CONCURRENCY = MAX_HOST_CONCURRENCY;

function isCancelError(error: unknown): boolean {
  const text = String(error);
  return text.includes("已取消") || text.includes("被取消") || /cancel(?:led|ed)/i.test(text);
}

function tunnelHostKeys(tunnel: Tunnel, hosts: Snapshot["config"]["hosts"]): string[] {
  const keys: string[] = [tunnel.host_id];
  const jumpHostId = hosts.find((host) => host.id === tunnel.host_id)?.jump_host_id;
  if (jumpHostId && jumpHostId !== tunnel.host_id) keys.push(jumpHostId);
  return keys;
}

function formatInFlightResult(command: BatchCommand, names: string[]): string {
  const verb = command === "start_tunnel" ? "启动" : "停止";
  if (names.length <= 1) {
    return `正在${verb}：${names[0] ?? ""}`;
  }
  const preview = names.slice(0, 2).join("、");
  return `正在并发${verb}（进行中 ${names.length} 项）：${preview}${names.length > 2 ? " 等" : ""}`;
}

export function useBatchActions(
  loadData: () => Promise<void>,
  actionLock: React.RefObject<boolean>,
  onTunnelUsed?: (ids: string[]) => void,
) {
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const cancel = useRef(false);
  const [cancelRequested, setCancelRequested] = useState(false);
  const [progress, setProgress] = useState({ done: 0, total: 0 });
  const [retry, setRetry] = useState<{ command: BatchCommand; items: Tunnel[] } | null>(null);
  const [result, setResult] = useState("");

  const run = async (
    command: BatchCommand,
    items: Tunnel[],
    initialStopEpoch?: number,
    initialGeneration?: number,
    initialInstances?: ActiveInstance[],
  ) => {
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
    let cancelled = 0;
    const failures: string[] = [];
    const failedItems: Tunnel[] = [];
    const startedIds: string[] = [];
    try {
      const latest = await invoke<Snapshot>("get_snapshot");
      if (initialStopEpoch !== undefined && latest.stopEpoch !== initialStopEpoch) {
        setRetry(null);
        setResult("批量操作已取消：状态已变化，请重新操作");
        return;
      }
      if (
        command === "start_tunnel"
        && initialGeneration !== undefined
        && latest.configGeneration !== undefined
        && latest.configGeneration !== initialGeneration
      ) {
        setRetry(null);
        setResult("批量操作已取消：配置已变更，请刷新后重试");
        return;
      }
      setRetry(null);
      const queue: { tunnel: Tunnel; instanceId?: number }[] = [];
      for (const selected of items) {
        if (cancel.current) break;
        const tunnel = latest.config.tunnels.find((item) => item.id === selected.id);
        const host = latest.config.hosts.find((item) => item.id === tunnel?.host_id);
        const status = tunnel
          ? (latest.statusesById ? latest.statusesById[tunnel.id] : latest.statuses[tunnel.name])
          : undefined;
        const state = status?.state ?? "stopped";
        const capturedInstance = initialInstances?.find(
          (item) => item.tunnelId === selected.id && !item.removedFromConfig,
        );
        const latestInstance = latest.activeInstances?.find(
          (item) => item.tunnelId === selected.id && !item.removedFromConfig,
        );
        const stopInstanceId = initialInstances !== undefined
          ? capturedInstance?.instanceId
          : latestInstance?.instanceId;
        const isStoppableState = state === "running" || state === "starting" || state === "reconnecting";
        const shouldSkip = !tunnel || (command === "start_tunnel"
          ? !tunnel.enabled || !host?.enabled || isStoppableState
          : !isStoppableState || (initialInstances !== undefined && stopInstanceId === undefined));
        if (shouldSkip) {
          skipped += 1;
          setProgress({ done: succeeded + skipped + cancelled + failures.length, total: items.length });
        } else {
          queue.push({ tunnel, instanceId: stopInstanceId });
        }
      }

      if (!cancel.current && queue.length > 0) {
        const pending = [...queue];
        const activeNames: string[] = [];
        const activeByHost = new Map<string, number>();
        const hostKeysOf = (tunnel: Tunnel) => tunnelHostKeys(tunnel, latest.config.hosts);
        const canDispatch = (entry: { tunnel: Tunnel; instanceId?: number }) => hostKeysOf(entry.tunnel)
          .every((key) => (activeByHost.get(key) ?? 0) < MAX_HOST_CONCURRENCY);
        let activeTotal = 0;
        const syncInFlight = () => {
          if (activeNames.length > 0) {
            setResult(formatInFlightResult(command, activeNames));
          }
        };

        await new Promise<void>((resolveAll) => {
          const schedule = () => {
            if (activeTotal === 0 && (cancel.current || pending.length === 0)) {
              resolveAll();
              return;
            }
            if (cancel.current) return;
            while (activeTotal < MAX_GLOBAL_CONCURRENCY && pending.length > 0) {
              const nextIndex = pending.findIndex(canDispatch);
              if (nextIndex < 0) break;
              const [{ tunnel, instanceId }] = pending.splice(nextIndex, 1);
              const keys = hostKeysOf(tunnel);
              activeTotal += 1;
              for (const key of keys) {
                activeByHost.set(key, (activeByHost.get(key) ?? 0) + 1);
              }
              activeNames.push(tunnel.name);
              syncInFlight();

              const payload = command === "start_tunnel"
                ? { id: tunnel.id, name: tunnel.name, expectedStopEpoch: latest.stopEpoch, expectedGeneration: latest.configGeneration }
                : {
                  id: tunnel.id,
                  name: tunnel.name,
                  ...(instanceId !== undefined ? { instanceId } : {}),
                  ...(latest.stopEpoch !== undefined ? { expectedStopEpoch: latest.stopEpoch } : {}),
                };
              void invoke(command, payload)
                .then(() => {
                  succeeded += 1;
                  if (command === "start_tunnel") startedIds.push(tunnel.id);
                })
                .catch((error) => {
                  if (isCancelError(error)) {
                    cancelled += 1;
                    cancel.current = true;
                    setCancelRequested(true);
                  } else {
                    failures.push(`${tunnel.name}: ${String(error)}`);
                    failedItems.push(tunnel);
                  }
                })
                .finally(() => {
                  activeTotal -= 1;
                  for (const key of keys) {
                    const count = (activeByHost.get(key) ?? 1) - 1;
                    if (count <= 0) activeByHost.delete(key);
                    else activeByHost.set(key, count);
                  }
                  const pos = activeNames.indexOf(tunnel.name);
                  if (pos >= 0) activeNames.splice(pos, 1);
                  setProgress({ done: succeeded + skipped + cancelled + failures.length, total: items.length });
                  syncInFlight();
                  schedule();
                });
            }
          };
          schedule();
        });
      }

      if (startedIds.length > 0) {
        onTunnelUsed?.(startedIds);
      }
      const remaining = items.length - succeeded - skipped - cancelled - failures.length;
      setRetry(failedItems.length ? { command, items: failedItems } : null);
      setResult(`批量操作${remaining || cancelled ? "已取消" : "完成"}：成功 ${succeeded}，跳过 ${skipped}，失败 ${failures.length}${cancelled ? `，已取消 ${cancelled}` : ""}${remaining ? `，未执行 ${remaining}` : ""}${failures.length ? `\n${failures.join("\n")}` : ""}`);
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
      if (lock.current) { cancel.current = true; setCancelRequested(true); }
      else { cancel.current = false; setCancelRequested(false); }
    },
  };
}
