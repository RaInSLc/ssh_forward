import type { Host, Status, Tunnel, TunnelGroup } from "./types";

export type TunnelUsageRecord = {
  count: number;
  lastUsedAt: number;
};

export type TunnelUsageMap = Record<string, TunnelUsageRecord>;
export type SortMode = "frequent" | "config";
export type StatusFilter = "all" | "running" | "stopped" | "error";

const USAGE_STORAGE_KEY = "ssh-forward-tunnel-usage";
const SORT_MODE_STORAGE_KEY = "ssh-forward-sort-mode";
const PINNED_STORAGE_KEY = "ssh-forward-pinned-tunnels";

export function storedSortMode(): SortMode {
  return localStorage.getItem(SORT_MODE_STORAGE_KEY) === "config" ? "config" : "frequent";
}

export function saveSortMode(mode: SortMode) {
  localStorage.setItem(SORT_MODE_STORAGE_KEY, mode);
}

export function loadPinnedIds(): string[] {
  try {
    const raw = localStorage.getItem(PINNED_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed)
      ? Array.from(new Set(parsed.filter((item): item is string => typeof item === "string" && item.length > 0)))
      : [];
  } catch {
    return [];
  }
}

export function togglePinnedId(current: string[], id: string): string[] {
  const next = current.includes(id) ? current.filter((item) => item !== id) : [id, ...current];
  try {
    localStorage.setItem(PINNED_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // 忽略受限存储异常。
  }
  return next;
}

export function loadTunnelUsage(): TunnelUsageMap {
  try {
    const raw = localStorage.getItem(USAGE_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const result: TunnelUsageMap = {};
    for (const [id, entry] of Object.entries(parsed as Record<string, unknown>)) {
      if (!entry || typeof entry !== "object") continue;
      const count = Number((entry as { count?: unknown }).count);
      const lastUsedAt = Number((entry as { lastUsedAt?: unknown }).lastUsedAt);
      if (Number.isFinite(count) && count > 0 && Number.isFinite(lastUsedAt) && lastUsedAt >= 0) {
        result[id] = { count: Math.floor(count), lastUsedAt };
      }
    }
    return result;
  } catch {
    return {};
  }
}

export function recordTunnelUsage(
  current: TunnelUsageMap,
  ids: string[],
  now = Date.now(),
): TunnelUsageMap {
  const uniqueIds = Array.from(new Set(ids.filter(Boolean)));
  if (!uniqueIds.length) return current;
  const next: TunnelUsageMap = { ...current };
  for (const id of uniqueIds) {
    const prev = next[id];
    next[id] = {
      count: (prev?.count ?? 0) + 1,
      lastUsedAt: Math.max(prev?.lastUsedAt ?? 0, now),
    };
  }
  try {
    localStorage.setItem(USAGE_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // 忽略受限环境下的持久化异常，保留内存态排序。
  }
  return next;
}

export function matchesStatusFilter(status: Status | undefined, filter: StatusFilter): boolean {
  const state = status?.state ?? "stopped";
  if (filter === "all") return true;
  if (filter === "running") return state === "running" || state === "starting";
  if (filter === "stopped") return state === "stopped" || state === "stopping";
  return state === "error" || state === "reconnecting" || state === "paused";
}

export function filterTunnels(
  tunnels: Tunnel[],
  hosts: Host[],
  statuses: Record<string, Status>,
  query: string,
  statusFilter: StatusFilter,
): Tunnel[] {
  const keyword = query.trim().toLowerCase();
  const hostById = new Map(hosts.map((host) => [host.id, host]));
  return tunnels.filter((tunnel) => {
    if (!matchesStatusFilter(statuses[tunnel.name], statusFilter)) return false;
    if (!keyword) return true;
    const host = hostById.get(tunnel.host_id);
    const haystack = [
      tunnel.name,
      tunnel.local.host,
      String(tunnel.local.port),
      tunnel.remote?.host ?? "",
      tunnel.remote ? String(tunnel.remote.port) : "",
      host?.name ?? "",
      host?.hostname ?? "",
    ].join(" ").toLowerCase();
    return haystack.includes(keyword);
  });
}

function isActiveStatus(status?: Status): boolean {
  return status?.state === "running" || status?.state === "starting" || status?.state === "reconnecting";
}

function activityRank(tunnel: Tunnel, status?: Status): number {
  if (isActiveStatus(status)) return 2;
  if (tunnel.auto_start) return 1;
  return 0;
}

export function sortTunnels(
  tunnels: Tunnel[],
  statuses: Record<string, Status>,
  usage: TunnelUsageMap,
  sortMode: SortMode,
  pinnedIds: string[] = [],
): Tunnel[] {
  if (tunnels.length <= 1) return tunnels;
  const pinned = new Set(pinnedIds);
  if (sortMode === "config" && pinned.size === 0) return tunnels;
  const order = new Map(tunnels.map((tunnel, index) => [tunnel.id, index]));
  return [...tunnels].sort((left, right) => {
    const pinDiff = Number(pinned.has(right.id)) - Number(pinned.has(left.id));
    if (pinDiff !== 0) return pinDiff;
    if (sortMode === "config") {
      return (order.get(left.id) ?? 0) - (order.get(right.id) ?? 0);
    }

    const leftUsage = usage[left.id];
    const rightUsage = usage[right.id];
    const countDiff = (rightUsage?.count ?? 0) - (leftUsage?.count ?? 0);
    if (countDiff !== 0) return countDiff;

    const recentDiff = (rightUsage?.lastUsedAt ?? 0) - (leftUsage?.lastUsedAt ?? 0);
    if (recentDiff !== 0) return recentDiff;

    const activeDiff = activityRank(right, statuses[right.name]) - activityRank(left, statuses[left.name]);
    if (activeDiff !== 0) return activeDiff;

    const enabledDiff = Number(right.enabled) - Number(left.enabled);
    if (enabledDiff !== 0) return enabledDiff;

    return (order.get(left.id) ?? 0) - (order.get(right.id) ?? 0);
  });
}

export function sortTunnelGroups(
  groups: TunnelGroup[],
  statuses: Record<string, Status>,
  usage: TunnelUsageMap,
  sortMode: SortMode,
  pinnedIds: string[] = [],
): TunnelGroup[] {
  const pinned = new Set(pinnedIds);
  const withSortedItems = groups.map((group) => ({
    ...group,
    tunnels: sortTunnels(group.tunnels, statuses, usage, sortMode, pinnedIds),
  }));
  if (withSortedItems.length <= 1) return withSortedItems;
  if (sortMode === "config" && pinned.size === 0) return withSortedItems;

  const order = new Map(withSortedItems.map((group, index) => [group.key, index]));
  const stats = new Map(
    withSortedItems.map((group) => {
      let pinnedCount = 0;
      let totalCount = 0;
      let latestUsedAt = 0;
      let activeCount = 0;
      for (const tunnel of group.tunnels) {
        if (pinned.has(tunnel.id)) pinnedCount += 1;
        const record = usage[tunnel.id];
        if (record) {
          totalCount += record.count;
          if (record.lastUsedAt > latestUsedAt) latestUsedAt = record.lastUsedAt;
        }
        if (isActiveStatus(statuses[tunnel.name])) activeCount += 1;
      }
      return [group.key, { pinnedCount, totalCount, latestUsedAt, activeCount }];
    }),
  );

  return [...withSortedItems].sort((left, right) => {
    if (left.key === "__orphan__" && right.key !== "__orphan__") return 1;
    if (right.key === "__orphan__" && left.key !== "__orphan__") return -1;

    const leftStat = stats.get(left.key)!;
    const rightStat = stats.get(right.key)!;
    if (rightStat.pinnedCount !== leftStat.pinnedCount) return rightStat.pinnedCount - leftStat.pinnedCount;
    if (sortMode === "config") {
      return (order.get(left.key) ?? 0) - (order.get(right.key) ?? 0);
    }
    if (rightStat.totalCount !== leftStat.totalCount) return rightStat.totalCount - leftStat.totalCount;
    if (rightStat.latestUsedAt !== leftStat.latestUsedAt) return rightStat.latestUsedAt - leftStat.latestUsedAt;
    if (rightStat.activeCount !== leftStat.activeCount) return rightStat.activeCount - leftStat.activeCount;
    return (order.get(left.key) ?? 0) - (order.get(right.key) ?? 0);
  });
}

export function formatUptime(startedAtMs?: number, now = Date.now()): string {
  if (!startedAtMs || startedAtMs <= 0) return "";
  const seconds = Math.max(0, Math.floor((now - startedAtMs) / 1000));
  if (seconds < 60) return "运行不足 1 分钟";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `已运行 ${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  const remMinutes = minutes % 60;
  if (hours < 24) return remMinutes ? `已运行 ${hours} 小时 ${remMinutes} 分` : `已运行 ${hours} 小时`;
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return remHours ? `已运行 ${days} 天 ${remHours} 小时` : `已运行 ${days} 天`;
}
