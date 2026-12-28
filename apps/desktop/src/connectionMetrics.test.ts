import { describe, expect, it } from "vitest";
import { bytePair, defaultFlow, nextMonitor, selectRows, selectSockets, size, summarize, trend, rttLabel, serviceCountLabel,
  type ForwardSample, type OverviewSample, type SocketSample } from "./connectionMetrics";

const socket: SocketSample = {
  pid: 42, role: "service", local: "[::1]:9000", peer: "[::1]:8001", family: "IPv6",
  state: "ESTABLISHED", created: "110401203099", rx: "9007199254740992", tx: "1024",
  rttMs: 12, retransmits: 0, dataNote: null, pathNote: null,
};

const row: ForwardSample = {
  id: "one", name: "演示", kind: "local", instanceId: 1, source: "手动启动",
  status: { state: "running" }, connections: [socket], pid: 42, serviceCount: 1,
  otherCount: 0, truncated: 0, removed: false, gateway: false,
  listen: "[::1]:9000", target: "db:5432", jump: { endpoint: "jump:22", auth: "password" },
  destination: { endpoint: "B:22", auth: "private_key" }, policy: "strict",
  planned: null, note: null,
};

const sample = (at: number, items = [row]): OverviewSample => ({
  session: "app", configEpoch: 1, configGeneration: 1, observedAt: 1000 + at, monotonicMs: at,
  tcpSupported: true, warnings: [], items,
});

const changed = (s: Partial<SocketSample>) => ({ ...row, connections: [{ ...socket, ...s }] });

describe("真实 TCP 采样语义", () => {
  it("本地和动态按接受方向计量，反向及外层按发起方向计量", () => {
    expect(bytePair(socket, "local")?.sent).toBe(9007199254740992n);
    expect(bytePair(socket, "dynamic")?.received).toBe(1024n);
    expect(bytePair(socket, "remote")?.sent).toBe(1024n);
    expect(bytePair({ ...socket, role: "transport" }, "local")?.sent).toBe(1024n);
    expect(bytePair({ ...socket, rx: null }, "local")).toBeNull();
    expect(size(null, true)).toBe("—");
    expect(size(0, true)).toBe("0 B/s");
  });

  it("首帧缺测与真零区分，大数字先精确相减，关闭后累计保留", () => {
    const baseline = nextMonitor(null, sample(0));
    expect(baseline.series.get(row.id)?.latest.measured).toBe(0);
    const next = nextMonitor(baseline, sample(2000, [changed({ rx: "9007199254740995" })]));
    const metrics = next.series.get(row.id)!;
    expect(metrics.latest).toMatchObject({ up: 1.5, down: 0, measured: 1 });
    const closed = nextMonitor(next, sample(3000, [{ ...row, serviceCount: 0, connections: [] }]));
    expect(closed.series.get(row.id)?.total).toEqual({ sent: 3n, received: 0n });
    expect(closed.series.get(row.id)?.latest.measured).toBe(0);
  });

  it("计数回退、换进程、连接复用、实例切替、暂停或会话代次变化均不跨段计算", () => {
    const baseline = nextMonitor(null, sample(100));
    for (const item of [changed({ rx: "1" }), changed({ pid: 99 }), changed({ created: "other" }),
      changed({ tx: null }), { ...row, instanceId: 8 }]) {
      expect(nextMonitor(baseline, sample(1100, [item])).series.get(row.id)?.latest.measured).toBe(0);
    }
    for (const frame of [sample(6100), { ...sample(1100), session: "restart" },
      { ...sample(1100), configEpoch: 2 }]) {
      expect(nextMonitor(baseline, frame).series.get(row.id)?.latest.measured).toBe(0);
    }
    expect(nextMonitor(baseline, sample(90))).toBe(baseline);
    const renamed = nextMonitor(baseline, { ...sample(1100), configGeneration: 3 });
    expect(renamed.series.get(row.id)?.latest.measured).toBe(1);
  });

  it("只汇总业务连接，排除 SSH 外层与探测，缺失归属不显示为零", () => {
    const mixed: ForwardSample = { ...row, connections: [
      socket, { ...socket, role: "transport" }, { ...socket, role: "probe" },
      { ...socket, role: "listener", state: "LISTEN", tx: null, rx: null },
    ] };
    const other: ForwardSample = { ...row, id: "two", serviceCount: null, connections: [] };
    const list = [mixed, other];
    const next = nextMonitor(nextMonitor(null, sample(100, list)), sample(1100, list));
    expect(summarize(list, next.series)).toMatchObject({
      running: 2, counts: 1, unknown: 1, latest: { measured: 1, up: 0, down: 0 },
    });
    expect(selectRows(list, "8001", "local", "running")).toEqual([mixed]);
    expect(selectRows(list, "jump", "", "attention")).toEqual([]);
  });

  it("跳板按 B 的 SSH 传输独立计算，跨页累计与业务增量不相加", () => {
    const tunnel = { ...row, transport: { sent: "9007199254740995", received: "72" } };
    const second = { ...tunnel, transport: { sent: "9007199254741001", received: "80" } };
    const first = nextMonitor(null, sample(100, [tunnel]));
    const monitor = nextMonitor(first, sample(2100, [second]));
    expect(defaultFlow([second])).toBe("ssh");
    expect(defaultFlow([{ ...second, connections: [] }])).toBe("ssh");
    expect(summarize([second], monitor.series).latest).toMatchObject({ up: 0, down: 0 });
    expect(summarize([second], monitor.series, "ssh").latest).toMatchObject({
      up: 3, down: 4, measured: 1, count: 1,
    });
    expect(monitor.series.get(row.id)?.ssh.amount?.sent).toBe(9007199254741001n);
    for (const item of [{ ...second, instanceId: 2 }, { ...second, transport: null }, tunnel]) {
      const series = nextMonitor(monitor, sample(3100, [item])).series.get(row.id)!;
      expect(series.ssh.latest.measured).toBe(0);
    }
    const paused = nextMonitor(monitor, sample(3500, [second]), true);
    expect(paused.series.get(row.id)?.ssh.latest).toMatchObject({ measured: 0, breakBefore: true });
    expect(paused.series.get(row.id)?.latest.measured).toBe(0);
    const gap = nextMonitor(monitor, sample(9300, [second]));
    expect(gap.series.get(row.id)?.ssh.latest.measured).toBe(0);
  });

  it("跳板累计仅限当前运行的可计量实例，保留大整数并区分未知", () => {
    const a = { ...row, transport: { sent: "9007199254740995", received: "12" } };
    const b = { ...row, id: "two", transport: { sent: "11", received: "42" } };
    const missing = { ...row, id: "three" };
    const stopped = { ...a, id: "four", status: { state: "stopped" as const } };
    const rows = [a, b, missing, stopped];
    const { series } = nextMonitor(null, sample(100, rows));
    expect(summarize(rows, series, "ssh").total).toEqual({ sent: 9007199254741006n, received: 54n });
    expect(summarize([b], series, "ssh").total).toEqual({ sent: 11n, received: 42n });
    expect(summarize([stopped, missing], series, "ssh").total).toBeNull();
    expect(summarize(rows, series, "service").total).toBeNull();
  });

  it("TCP 按双向速率、RTT 或首次发现排序，缺失排后且不改动原样本", () => {
    const src = nextMonitor(null, sample(100)).series.get(row.id)!.sockets[0];
    const list = [
      { ...src, pid: 1, rttMs: null, firstSeen: 100 },
      { ...src, pid: 2, rttMs: 50, rate: { up: 5, down: 0 }, firstSeen: 300 },
      { ...src, pid: 3, rttMs: 0, rate: { up: 3, down: 4 }, firstSeen: 200 },
    ];
    expect(selectSockets(list, "", "established", "speed").map((s) => s.pid)).toEqual([3, 2, 1]);
    expect(selectSockets(list, "", "", "rtt").map((s) => s.pid)).toEqual([2, 3, 1]);
    expect(selectSockets(list, "service", "ipv6", "newest").map((s) => s.pid)).toEqual([2, 3, 1]);
    expect(selectSockets(list, "transport", "", "default")).toHaveLength(0);
    expect(list.map((s) => s.pid)).toEqual([1, 2, 3]);
  });

  it("近一分钟限长，对已结束的实例清除旧曲线和速率", () => {
    let monitor = nextMonitor(null, sample(0));
    for (let i = 1; i < 100; i++) monitor = nextMonitor(monitor, sample(i * 1000));
    expect(monitor.series.get(row.id)?.points).toHaveLength(61);
    monitor = nextMonitor(monitor, sample(100000, [{ ...row, instanceId: 2 }]));
    expect(monitor.series.get(row.id)?.points).toHaveLength(1);
    expect(monitor.series.get(row.id)?.total).toBeNull();
    expect(monitor.events[0].state).toContain("#2");
  });
});

describe("可见范围和统计来源", () => {
  const ip = { ...row, jump: null, transport: { sent: "1100", received: "900" } };

  it("直连和跳板各计一次目标 SSH 字节，不与业务 TCP 和外层重复", () => {
    const a = { ...row, id: "a", transport: { sent: "500", received: "70" } };
    const items = [ip, a];
    const first = nextMonitor(null, sample(0, items));
    const second = [{ ...ip, transport: { sent: "1120", received: "910" } },
      { ...a, transport: { sent: "508", received: "112" } }];
    const next = nextMonitor(first, sample(2000, second));
    expect(summarize(second, next.series, "ssh")).toMatchObject({
      latest: { up: 14, down: 26, measured: 2, count: 2 }, total: { sent: 1628n, received: 1022n },
    });
    expect(summarize(second, next.series, "service").latest.up).toBe(0);
    expect(trend(next, "ssh", "running", "", new Set(["a"]))[1]).toMatchObject({ up: 4, down: 21 });
  });

  it("混合覆盖优先稳定显示 SSH，业务连接增减不会切换口径", () => {
    const native = { ...row, id: "native", jump: null, transportNote: "保留原 SSH 路由" };
    const other = { ...native, id: "other" };
    const rows = [ip, native, other];
    expect(defaultFlow(rows)).toBe("ssh");
    const start = nextMonitor(null, sample(10, rows));
    const end = nextMonitor(start, sample(1010, rows));
    expect(summarize(rows, end.series, "ssh").latest).toMatchObject({ measured: 1, partial: true });
    expect(summarize(rows, end.series, "service").latest.measured).toBe(3);
    const partiallyKnown = { ...native, serviceCount: 2 };
    const last = nextMonitor(end, sample(2010, [partiallyKnown]));
    expect(last.series.get(native.id)?.latest).toMatchObject({ measured: 1, partial: true });
    expect(defaultFlow([native, other])).toBe("service");
  });

  it("停止不会重写过去的流量，重启时无跨实例突刺", () => {
    const m0 = nextMonitor(null, sample(100, [ip]));
    const m1 = nextMonitor(m0, sample(1100, [{ ...ip, transport: { sent: "1110", received: "920" } }]));
    const m2 = nextMonitor(m1, sample(2100, []));
    const m3 = nextMonitor(m2, sample(3100, [{ ...ip, instanceId: 8 }]));
    const points = trend(m3, "ssh", "running", "local");
    expect(points.map((p) => p.count)).toEqual([1, 1, 0, 1]);
    expect(points.map((p) => p.measured)).toEqual([0, 1, 0, 0]);
    expect(points[1]).toMatchObject({ up: 10, down: 20 });
  });

  it("一条缺测即留下断点，已知数只作下界，不把缺失画成下跌", () => {
    const other = { ...row, id: "other", serviceCount: null, connections: [] };
    const m = nextMonitor(null, sample(0, [ip, other]));
    const res = summarize([ip, other], m.series, "service");
    expect(res.unknown).toBe(1);
    expect(serviceCountLabel(res.counts, res.unknown)).toBe("≥ 1");
    expect(serviceCountLabel(0, 1)).toBe("—");
    expect(trend(m, "service", "running", "")[0].count).toBeNull();
    expect(trend(m, "service", "connected", "")[0].count).toBe(1);
    expect(trend(m, "service", "running", "", new Set([ip.id]))[0].count).toBe(1);
  });

  it("来源切换和暂停切断增量，TCP 时延单位可追溯", () => {
    const start = nextMonitor(null, sample(100, [changed({ byteSource: "estats" })]));
    const next = nextMonitor(start, sample(1100, [changed({ byteSource: "ssh" })]));
    expect(next.series.get(row.id)?.latest.measured).toBe(0);
    expect(rttLabel({ ...socket, rttUs: 1205 })).toBe("1.21 ms");
    expect(rttLabel({ ...socket, rttUs: 250 })).toBe("250 µs");
    expect(rttLabel({ ...socket, rttMs: null })).toBe("—");
  });

  it("未运行的残留数据不进入业务速率、汇总、默认选择或 TCP 数", () => {
    const old: ForwardSample = { ...ip, status: { state: "stopped" } };
    const monitor = nextMonitor(nextMonitor(null, sample(0, [ip])), sample(1100, [old]));
    const totals = summarize([old], monitor.series, "ssh");
    expect(totals).toMatchObject({ running: 0, counts: 0, total: null, latest: { measured: 0 } });
    expect(defaultFlow([old])).toBe("service");
    expect(selectRows([old], "", "", "connected")).toHaveLength(0);
  });
});
