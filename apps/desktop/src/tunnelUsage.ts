import type { Status, Tunnel, TunnelGroup } from "./types";

export type TunnelUsageRecord = {
  count: number;
  lastUsedAt: number;
};

export type TunnelUsageMap = Record<string, TunnelUsageRecord>;
export type SortMode = "frequent" | "config";

const USAGE_STORAGE_KEY = "ssh-forward-tunnel-usage";
const SORT_MODE_STORAGE_KEY = "ssh-forward-sort-mode";

export function storedSortMode(): SortMode {
  return localStorage.getItem(SORT_MODE_STORAGE_KEY) === "config" ? "config" : "frequent";
}

export function saveSortMode(mode: SortMode) {
  localStorage.setItem(SORT_MODE_STORAGE_KEY, mode);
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
): Tunnel[] {
  if (sortMode === "config" || tunnels.length <= 1) return tunnels;
  const order = new Map(tunnels.map((tunnel, index) => [tunnel.id, index]));
  return [...tunnels].sort((left, right) => {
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
): TunnelGroup[] {
  const withSortedItems = groups.map((group) => ({
    ...group,
    tunnels: sortTunnels(group.tunnels, statuses, usage, sortMode),
  }));
  if (sortMode === "config" || withSortedItems.length <= 1) return withSortedItems;

  const order = new Map(withSortedItems.map((group, index) => [group.key, index]));
  const stats = new Map(
    withSortedItems.map((group) => {
      let totalCount = 0;
      let latestUsedAt = 0;
      let activeCount = 0;
      for (const tunnel of group.tunnels) {
        const record = usage[tunnel.id];
        if (record) {
          totalCount += record.count;
          if (record.lastUsedAt > latestUsedAt) latestUsedAt = record.lastUsedAt;
        }
        if (isActiveStatus(statuses[tunnel.name])) activeCount += 1;
      }
      return [group.key, { totalCount, latestUsedAt, activeCount }];
    }),
  );

  return [...withSortedItems].sort((left, right) => {
    if (left.key === "__orphan__" && right.key !== "__orphan__") return 1;
    if (right.key === "__orphan__" && left.key !== "__orphan__") return -1;

    const leftStat = stats.get(left.key)!;
    const rightStat = stats.get(right.key)!;
    if (rightStat.totalCount !== leftStat.totalCount) return rightStat.totalCount - leftStat.totalCount;
    if (rightStat.latestUsedAt !== leftStat.latestUsedAt) return rightStat.latestUsedAt - leftStat.latestUsedAt;
    if (rightStat.activeCount !== leftStat.activeCount) return rightStat.activeCount - leftStat.activeCount;
    return (order.get(left.key) ?? 0) - (order.get(right.key) ?? 0);
  });
}

