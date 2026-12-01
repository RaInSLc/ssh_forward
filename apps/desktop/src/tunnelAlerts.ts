import type { AlertKind, Status } from "./types";

export type AlertPayload = {
  tunnel: string;
  kind: AlertKind;
  message: string;
  paused: boolean;
};

const ALERT_STATES = new Set(["reconnecting", "paused"]);

// 一次故障按类别和阶段去重；倒计时、原文变化及 starting 不代表恢复。
export function collectAlerts(statuses: Record<string, Status>, known: Map<string, Set<string>>) {
  const alerts: AlertPayload[] = [];
  for (const tunnel of known.keys()) {
    if (!(tunnel in statuses)) known.delete(tunnel);
  }
  for (const [tunnel, status] of Object.entries(statuses)) {
    if (["running", "stopped", "error"].includes(status.state)) {
      known.delete(tunnel);
      continue;
    }
    if (!status.alertKind || !ALERT_STATES.has(status.state) || !status.message) continue;
    const key = `${status.alertKind}:${status.state}`;
    const seen = known.get(tunnel) ?? new Set<string>();
    if (seen.has(key)) continue;
    seen.add(key);
    known.set(tunnel, seen);
    alerts.push({ tunnel, kind: status.alertKind, message: status.message,
      paused: status.state === "paused" });
  }
  return alerts;
}

// 未关闭的故障合并在同一提示中；恢复、停止和删除的条目不再留在弹窗里。
export function mergeAlerts(current: AlertPayload[], fresh: AlertPayload[], statuses: Record<string, Status>) {
  const merged = new Map<string, AlertPayload>();
  for (const alert of [...current, ...fresh]) {
    const status = statuses[alert.tunnel];
    if (!status || !["starting", "reconnecting", "paused"].includes(status.state)) continue;
    merged.set(alert.tunnel, status.alertKind && status.message && ALERT_STATES.has(status.state)
      ? { tunnel: alert.tunnel, kind: status.alertKind, message: status.message, paused: status.state === "paused" }
      : alert);
  }
  return [...merged.values()];
}
