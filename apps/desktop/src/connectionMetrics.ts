import type { AuthType, HostKeyPolicy, Status, TunnelType } from "./types";

export type SocketSample = {
  pid: number;
  local: string;
  peer: string | null;
  family: "IPv4" | "IPv6";
  role: "service" | "transport" | "listener" | "probe";
  state: string;
  created: string | null;
  rx: string | null;
  tx: string | null;
  rttMs: number | null;
  rttUs?: number | null;
  retransmittedBytes?: number | null;
  byteSource?: "estats" | "ssh";
  retransmits: number | null;
  dataNote: string | null;
  pathNote: string | null;
};

type Hop = { endpoint: string; auth: AuthType };
type KeyRecord = { algorithm: string; fingerprint: string; added: boolean };
export type TcpOrder = "default" | "speed" | "rtt" | "newest";

export type ForwardSample = {
  id: string;
  name: string;
  kind: TunnelType;
  instanceId: number | null;
  status: Status;
  source: string | null;
  removed: boolean;
  listen: string;
  target: string;
  planned: string | null;
  jump: Hop | null;
  destination: Hop | null;
  policy: HostKeyPolicy;
  records?: { jump: KeyRecord | null; target: KeyRecord | null } | null;
  gateway: boolean;
  pid: number | null;
  transport?: { sent: string; received: string } | null;
  transportNote?: string;
  serviceCount: number | null;
  otherCount: number;
  truncated: number;
  note: string | null;
  connections: SocketSample[];
};

export type OverviewSample = {
  session: string;
  configEpoch: number;
  configGeneration: number;
  observedAt: number;
  monotonicMs: number;
  warnings: string[];
  tcpSupported: boolean;
  items: ForwardSample[];
};

type Bytes = { sent: bigint; received: bigint };
export type Rate = { up: number; down: number };
type Reading = SocketSample & {
  key: string;
  firstSeen: number;
  amount: Bytes | null;
  delta: Bytes | null;
  rate: Rate | null;
};
export type Point = Rate & {
  at: number;
  measured: number;
  count: number | null;
  breakBefore?: boolean;
  partial?: boolean;
};
type SampleRow = {
  id: string;
  kind: TunnelType;
  attention: boolean;
  business: Point;
  transport: Point;
};
type Frame = { at: number; rows: SampleRow[] };
export type Flow = "service" | "ssh";
type TransportSeries = { amount: Bytes | null; points: Point[]; latest: Point };

export type Series = {
  key: string;
  sockets: Reading[];
  ssh: TransportSeries;
  points: Point[];
  total: Bytes | null;
  since: number;
  latest: Point;
};
export type Monitor = {
  sample: OverviewSample;
  history: Frame[];
  series: Map<string, Series>;
  events: { at: number; id: string; state: string; detail: string }[];
};

export const MAX_GAP = 5000;
export const PERIOD = 60_000;
export const instanceKey = (item: ForwardSample) => JSON.stringify([item.id, item.instanceId]);
export const kindLabel = { local: "本地", remote: "反向", dynamic: "动态" };
export const stateLabel = {
  running: "运行中", starting: "启动中", stopping: "停止中", stopped: "已停止",
  paused: "已暂停", error: "异常", reconnecting: "重连中",
};

export function bytePair(s: SocketSample, kind: TunnelType): Bytes | null {
  if (s.rx === null || s.tx === null || !/^\d+$/.test(s.rx) || !/^\d+$/.test(s.tx)) return null;
  // Incoming data on a local or SOCKS listener flows towards the service.
  const inbound = s.role === "service" && kind !== "remote";
  return {
    sent: BigInt(inbound ? s.rx : s.tx),
    received: BigInt(inbound ? s.tx : s.rx),
  };
}

function observeTransport(item: ForwardSample, at: number, elapsed: number, old?: TransportSeries): TransportSeries {
  const value = item.transport;
  const amount = item.status.state === "running" && value &&
    /^\d+$/.test(value.sent) && /^\d+$/.test(value.received)
    ? { sent: BigInt(value.sent), received: BigInt(value.received) } : null;
  const latest = { at, up: 0, down: 0, measured: 0, count: item.serviceCount };
  if (elapsed > 0 && elapsed <= MAX_GAP && amount && old?.amount &&
    amount.sent >= old.amount.sent && amount.received >= old.amount.received) {
    latest.up = Number(amount.sent - old.amount.sent) * 1000 / elapsed;
    latest.down = Number(amount.received - old.amount.received) * 1000 / elapsed;
    latest.measured = 1;
  }
  const points = [...(old?.points ?? []).filter((p) => at - p.at <= PERIOD), latest].slice(-90);
  return { amount, latest, points };
}

export function defaultFlow(items: ForwardSample[]): Flow {
  // Opening another business connection must not silently change the chart's units.
  return items.some(hasTransport) ? "ssh" : "service";
}

export const isRunning = (item: ForwardSample) => item.status.state === "running";
export const hasClients = (item: ForwardSample) => isRunning(item) && (item.serviceCount ?? 0) > 0;
export const hasTransport = (item: ForwardSample) =>
  isRunning(item) && !!item.transport && /^\d+$/.test(item.transport.sent) && /^\d+$/.test(item.transport.received);
export const hasBusinessBytes = (item: ForwardSample) => isRunning(item) && item.connections.some((s) =>
  s.state === "ESTABLISHED" && s.role === "service" && bytePair(s, item.kind) !== null);

export function serviceCountLabel(known: number, missing: number) {
  return !missing ? String(known) : known > 0 ? `≥ ${known}` : "—";
}

export function rttValue(socket: SocketSample) {
  return socket.rttUs != null ? socket.rttUs / 1000 : socket.rttMs;
}

export function rttLabel(socket: SocketSample) {
  const rtt = rttValue(socket);
  return rtt == null ? "—" : rtt < 1 && rtt > 0 ? `${Math.round(rtt * 1000)} µs` : `${Number(rtt.toFixed(2))} ms`;
}

function observeForward(item: ForwardSample, sample: OverviewSample, old?: Series, gap = false): Series {
  const key = instanceKey(item);
  const now = sample.monotonicMs;
  const previous = old?.key === key ? old : undefined;
  const elapsed = gap ? 0 : now - (previous?.latest.at ?? now);
  const continuous = elapsed > 0 && elapsed <= MAX_GAP;
  const before = new Map(previous?.sockets.map((s) => [s.key, s]));
  const latest: Point = { at: now, up: 0, down: 0, measured: 0, count: item.serviceCount, breakBefore: gap };
  let total = previous?.total ?? null;
  const sockets = item.connections.map((s): Reading => {
    const id = JSON.stringify([s.pid, s.role, s.family, s.local, s.peer, s.created, s.byteSource]);
    const last = continuous ? before.get(id) : undefined;
    const amount = bytePair(s, item.kind);
    const reset = amount && last?.amount &&
      (amount.sent < last.amount.sent || amount.received < last.amount.received);
    const delta = isRunning(item) && !reset && amount && last?.amount && s.state === "ESTABLISHED"
      && last.state === "ESTABLISHED" ? {
        sent: amount.sent - last.amount.sent,
        received: amount.received - last.amount.received,
      } : null;
    const rate = delta ? {
      up: Number(delta.sent) * 1000 / elapsed, down: Number(delta.received) * 1000 / elapsed,
    } : null;
    if (s.role === "service" && delta && rate) {
      latest.measured++;
      latest.up += rate.up;
      latest.down += rate.down;
      total = {
        sent: (total?.sent ?? 0n) + delta.sent,
        received: (total?.received ?? 0n) + delta.received,
      };
    }
    return { ...s, key: id, firstSeen: !reset && last ? last.firstSeen : sample.observedAt,
      amount, delta, rate };
  });
  latest.partial = item.serviceCount === null || latest.measured < item.serviceCount;
  const points = [...(previous?.points ?? []).filter((p) => now - p.at <= PERIOD), latest].slice(-90);
  const ssh = observeTransport(item, now, elapsed, previous?.ssh);
  ssh.latest.breakBefore = gap;
  return { key, sockets, points, latest, total, ssh, since: previous?.since ?? sample.observedAt };
}

export function nextMonitor(previous: Monitor | null, sample: OverviewSample, gap = false): Monitor {
  const matches = previous?.sample.session === sample.session &&
    previous.sample.configEpoch === sample.configEpoch;
  const prior = matches ? previous : null;
  if (prior && (sample.monotonicMs <= prior.sample.monotonicMs ||
    sample.configGeneration < prior.sample.configGeneration)) return prior;
  const series = new Map<string, Series>();
  const previousRows = new Map(prior?.sample.items.map((item) => [item.id, item]));
  const events = prior?.events.slice() ?? [];
  for (const item of sample.items) {
    series.set(item.id, observeForward(item, sample, prior?.series.get(item.id), gap));
    const old = previousRows.get(item.id);
    if (!old || old.status.state !== item.status.state || old.instanceId !== item.instanceId ||
      old.status.configDrift !== item.status.configDrift) {
      const transition = old ? `${stateLabel[old.status.state]} → ` : "首次观测 · ";
      const number = item.instanceId === null ? "" : ` #${item.instanceId}`;
      events.unshift({ at: sample.observedAt, id: item.id,
        state: transition + stateLabel[item.status.state] + number,
        detail: item.status.configDrift || item.status.message || item.source || "" });
    }
  }
  // Keep only the sampled values and identities. Recomputing the past from
  // today's live rows would erase a stopped tunnel's earlier traffic.
  const history = (prior?.history ?? []).filter((frame) => sample.monotonicMs - frame.at <= PERIOD);
  history.push({
    at: sample.monotonicMs,
    rows: sample.items.filter(isRunning).map((item) => {
      const entry = series.get(item.id)!;
      return { id: item.id, kind: item.kind, attention: needsAttention(item),
        business: entry.latest, transport: entry.ssh.latest };
    }),
  });
  return { sample, series, history: history.slice(-90), events: events.slice(0, 250) };
}

function aggregate(at: number, rows: SampleRow[], flow: Flow): Point {
  const point: Point = { at, count: 0, up: 0, down: 0, measured: 0 };
  for (const row of rows) {
    const sample = flow === "ssh" ? row.transport : row.business;
    if (sample.breakBefore) point.breakBefore = true;
    // A partial table cannot be drawn as a measured fall in the connection count.
    if (sample.count === null) point.count = null;
    else if (point.count !== null) point.count += sample.count;
    if (sample.count === null && flow === "service" ||
      sample.measured < (flow === "ssh" ? 1 : sample.count ?? 0)) point.partial = true;
    point.up += sample.up;
    point.down += sample.down;
    point.measured += sample.measured;
  }
  return point;
}

export function trend(monitor: Monitor, flow: Flow, state: string, kind: string, ids?: Set<string>) {
  return monitor.history.map(({ at, rows }) => {
    const matching = rows.filter((r) => (!ids || ids.has(r.id)) && (!kind || kind === r.kind) &&
      (state === "attention" ? r.attention : state === "connected" ? (r.business.count ?? 0) > 0 :
        !state || state === "running"));
    return aggregate(at, matching, flow);
  });
}

export function summarize(items: ForwardSample[], series: Map<string, Series>, flow: Flow = "service") {
  const running = items.filter(isRunning);
  const unknown = running.filter((item) => item.serviceCount === null).length;
  const counts = running.reduce((n, item) => n + (item.serviceCount ?? 0), 0);
  const total: Bytes = { sent: 0n, received: 0n };
  let observed = 0;
  const rows: SampleRow[] = [];
  for (const item of running) {
    const entry = series.get(item.id);
    if (!entry || entry.key !== instanceKey(item)) continue;
    const amount = flow === "service" ? entry.total : entry.ssh.amount;
    if (amount) {
      observed++;
      total.sent += amount.sent;
      total.received += amount.received;
    }
    rows.push({ id: item.id, kind: item.kind, attention: needsAttention(item),
      business: entry.latest, transport: entry.ssh.latest });
  }
  const latest = aggregate(rows[0]?.business.at ?? 0, rows, flow);
  return { running: running.length, counts, unknown, observed, total: observed ? total : null, latest };
}

export function size(value: number | bigint | null | undefined, rate = false) {
  if (value == null) return "—";
  let n = Number(value);
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) { i++; n /= 1024; }
  return `${n.toFixed(i > 0 && n < 100 ? 1 : 0)} ${units[i]}${rate ? "/s" : ""}`;
}

export function clock(ms: number) {
  return new Date(ms).toLocaleTimeString("zh-CN", { hour12: false });
}

export function needsAttention(item: ForwardSample) {
  return Boolean(item.status.configDrift || item.removed || item.status.message || item.note ||
    ["paused", "error", "reconnecting"].includes(item.status.state));
}

export function selectRows(items: ForwardSample[], query: string, kind: string, state: string) {
  const term = query.trim().toLowerCase();
  return items.filter((item) => {
    if (kind && item.kind !== kind) return false;
    if (state === "attention" ? !needsAttention(item)
      : state === "connected" ? !hasClients(item) : state && state !== item.status.state) return false;
    return !term || [item.name, item.listen, item.target, item.destination?.endpoint,
      item.jump?.endpoint, item.pid, item.planned, ...item.connections.flatMap((c) => [c.pid, c.local, c.peer])]
      .join(" ").toLowerCase().includes(term);
  }).sort((a, b) => Number(needsAttention(b)) - Number(needsAttention(a)) ||
    Number(isRunning(b)) - Number(isRunning(a)) || (b.serviceCount ?? -1) - (a.serviceCount ?? -1) ||
    a.name.localeCompare(b.name, "zh-CN", { numeric: true }));
}

export function selectSockets(all: Reading[], role: string, query: string, order: TcpOrder) {
  const term = query.trim().toLowerCase();
  const list = all.filter((s) => (!role || role === s.role) && (!term ||
    [s.local, s.peer, s.pid, s.state, s.family].join(" ").toLowerCase().includes(term)));
  if (order === "default") return list;
  const value = (s: Reading) => {
    if (order === "rtt") return rttValue(s) ?? -1;
    if (order === "newest") return s.firstSeen;
    return s.rate ? s.rate.up + s.rate.down : -1;
  };
  return list.sort((a, b) => value(b) - value(a));
}
