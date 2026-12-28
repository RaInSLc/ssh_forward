import {
  defaultFlow, hasBusinessBytes, hasClients, hasTransport, isRunning, serviceCountLabel,
  size, summarize, trend, type Flow, type ForwardSample, type Monitor,
} from "../connectionMetrics";
import { FlowControls, direction } from "./FlowControls";
import { TrafficChart } from "./TrafficChart";

type Props = {
  monitor: Monitor;
  showTrend: boolean;
  rows: ForwardSample[];
  kind: string;
  state: string;
  search: boolean;
  flow: Flow;
  change: (flow: Flow) => void;
};

function Metric({ title, value, hint, tone }: {
  title: string; value: string; hint: string; tone: string;
}) {
  return <div className={`ov-metric ${tone}`}>
    <span>{title}</span><strong>{value}</strong><small>{hint}</small>
  </div>;
}

export function availableFlow(rows: ForwardSample[], preference: Flow | null): Flow {
  if (preference === "ssh" && rows.some(hasTransport)) return "ssh";
  if (preference === "service") return "service";
  return defaultFlow(rows);
}

export function OverviewStats({ monitor, showTrend, rows, kind, state, search, flow, change }: Props) {
  const items = rows.filter(isRunning);
  if (!items.length) return null;
  const { series, sample } = monitor;
  const totals = summarize(rows, series, flow);
  const { latest, counts, unknown, running, total } = totals;
  const ssh = flow === "ssh";
  const [up, down] = direction(ssh);
  const connected = items.filter(hasClients).length;
  const idle = items.filter((item) => item.serviceCount === 0).length;
  const metered = items.filter(hasTransport).length;
  const measured = latest.measured;
  const anyBytes = ssh ? metered > 0 : items.some(hasBusinessBytes);
  const showBytes = anyBytes || total !== null;
  const points = trend(monitor, flow, state, kind, search ? new Set(items.map((i) => i.id)) : undefined);
  const allUnknown = unknown === running;
  const reason = anyBytes ? "等待连续采样" : !sample.tcpSupported ? "此平台暂不提供 TCP 统计" :
    allUnknown ? "当前无法确认 TCP 归属" : !counts ? "暂无已建立的业务连接" :
      items.flatMap((x) => x.connections).find((s) => s.role === "service" && s.dataNote)?.dataNote ??
      "当前没有可用的业务字节计数";
  const coverage = ssh ? measured ? `可测速 ${measured} / ${running} 条隧道` :
    `已计量 ${metered} / ${running} 条，等待测速` :
    `已测速 ${measured} 个业务连接${unknown ? "，部分连接缺测" : `，共 ${counts} 个`}`;
  const partial = measured > 0 && latest.partial;
  const prefix = partial ? "部分 " : "";
  const label = ssh && metered === running ? "累计" : "已测累计";
  const cumulative = (amount?: bigint) => amount === undefined ? reason : `${label} ${size(amount)}`;
  const graph = showTrend && points.some((p) => p.count !== null || p.measured);
  return <>
    <div className="ov-summary">
      <Metric title="运行隧道" value={String(running)} tone="green"
        hint={allUnknown || (unknown && !connected) ? "连接数待确认" : `${serviceCountLabel(connected, unknown)} 条有业务连接`} />
      <Metric title="业务 TCP" value={serviceCountLabel(counts, unknown)} tone="ink"
        hint={unknown ? `${unknown} 条隧道缺测` : "仅已建立的连接"} />
      {showBytes ? <>
        <Metric title={`↑ ${prefix}${up}`} value={measured ? size(latest.up, true) : anyBytes ? "采样中" : "暂无数据"}
          hint={cumulative(total?.sent)} tone="blue" />
        <Metric title={`↓ ${prefix}${down}`} value={measured ? size(latest.down, true) : anyBytes ? "采样中" : "暂无数据"}
          hint={cumulative(total?.received)} tone="green" />
      </> : <>
        <Metric title="空闲隧道" value={serviceCountLabel(idle, unknown)} tone="blue" hint="运行中，无业务连接" />
        <Metric title="经跳板" value={String(items.filter((r) => r.jump).length)}
          tone="ink" hint={`直连 ${items.filter((r) => !r.jump).length} 条`} />
      </>}
    </div>
    {graph && <TrafficChart key={flow} ssh={ssh} points={points} observedAt={sample.observedAt} reason={reason} />}
    <div className="ov-info ov-coverage">
      {metered > 0 && <FlowControls flow={flow} change={change} />}
      <span>{!anyBytes ? reason + (items.some((x) => x.transportNote) ? " · SSH 计量范围见详情" : "") :
        ssh ? `${coverage} · SSH 含协议开销` :
        `${coverage} · 按本页观测增量累计`}</span>
    </div>
  </>;
}
