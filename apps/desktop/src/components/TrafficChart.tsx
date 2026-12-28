import { useId, useState } from "react";
import { direction } from "./FlowControls";
import { clock, MAX_GAP, PERIOD, size, type Point } from "../connectionMetrics";

type ChartMode = "rate" | "count";
type Metric = "up" | "down" | "count";
const palette = { up: "var(--ov-blue)", down: "var(--ov-green)", count: "var(--ov-blue)" };

const read = (point: Point, key: Metric) =>
  key === "count" ? point.count : point.measured ? point[key] : null;

function Line({ points, metric, top }: { points: Point[]; metric: Metric; top: number }) {
  const gradient = useId();
  const latest = points.at(-1)?.at ?? 0;
  const color = palette[metric];
  const groups: Array<{ x: number; y: number }[]> = [];
  let segment: { x: number; y: number }[] = [];
  let previous = 0;
  for (const point of points) {
    const value = read(point, metric);
    if (value === null || point.breakBefore || point.at - previous > MAX_GAP) segment = [];
    if (value === null) continue;
    if (!segment.length) groups.push(segment);
    segment.push({
      x: 600 * (1 - (latest - point.at) / PERIOD),
      y: 80 - (value / top) * 72,
    });
    previous = point.at;
  }
  return <>
    <defs><linearGradient id={gradient} x1="0" x2="0" y1="0" y2="1">
      <stop offset="0%" stopColor={color} stopOpacity=".18" />
      <stop offset="100%" stopColor={color} stopOpacity=".02" />
    </linearGradient></defs>
    {groups.map((group, i) => {
      const line = group.map((p) => `${p.x},${p.y}`).join(" ");
      const last = group[group.length - 1];
      return <g key={i}>
        <polygon points={`${group[0].x},80 ${line} ${last.x},80`} fill={`url(#${gradient})`} />
        <polyline points={line} fill="none" stroke={color} strokeWidth={2}
          strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
        <circle cx={last.x} cy={last.y} r={3.1} fill={color} />
      </g>;
    })}
  </>;
}

export function TrafficChart({ points, observedAt, reason, ssh }: {
  points: Point[]; observedAt: number; reason: string; ssh: boolean;
}) {
  const [up, down] = direction(ssh);
  const [mode, setMode] = useState<ChartMode | null>(null);
  const [cursor, setCursor] = useState<number | null>(null);
  const canMeasure = points.some((p) => p.measured > 0);
  const hasCounts = points.some((p) => p.count !== null);
  const currentRates = (points.at(-1)?.measured ?? 0) > 0;
  const showRates = canMeasure && (mode === "rate" || !hasCounts || (!mode && currentRates));
  const keys: Metric[] = showRates ? ["up", "down"] : ["count"];
  const values = points.flatMap((p) => keys.map((k) => read(p, k))).filter((n) => n !== null);
  const peak = Math.max(0, ...values);
  const incomplete = showRates && points.some((p) => p.partial && p.measured);
  const top = Math.max(1, peak);
  const format = (n: number | null) => showRates ? size(n, true) : n === null ? "—" : String(n);
  const end = points.at(-1)?.at ?? 0;
  const selected = cursor === null ? null : points.slice().reverse().find((p) => p.at <= cursor + 600 && cursor - p.at < 1800);
  return <div className="ov-card ov-trend">
    <div className="ov-line">
      <h2>近 60 秒</h2>
      {showRates ? <div className="ov-legend"><span>{up}</span><span>{down}</span></div>
        : <span className="ov-muted">已建立的业务连接</span>}
      <div className="ov-tabs">
        <button aria-pressed={!showRates} disabled={!hasCounts} title={hasCounts ? undefined : "当前没有完整连接数"}
          onClick={() => setMode("count")}>TCP 数</button>
        <button aria-pressed={showRates} disabled={!canMeasure} title={canMeasure ? undefined : reason}
          onClick={() => setMode("rate")}>收发速率</button>
      </div>
    </div>
    <div className="ov-plot" onPointerLeave={() => setCursor(null)}
      onPointerMove={(e) => {
        const rect = e.currentTarget.getBoundingClientRect();
        setCursor(end - PERIOD * (1 - (e.clientX - rect.left) / rect.width));
      }}>
      <svg viewBox="0 0 600 84" preserveAspectRatio="none" role="img"
        aria-label={showRates ? `${up}和${down}的每秒速率` : "业务 TCP 连接数趋势"}>
        {[8, 44, 80].map((y) => <path key={y} d={`M0 ${y} H600`} stroke="var(--ov-line)"
          vectorEffect="non-scaling-stroke" strokeDasharray={y === 80 ? undefined : "3 4"} />)}
        {keys.map((key) => <Line points={points} metric={key} top={top} key={key} />)}
      </svg>
      {values.length > 0 ? <span className="ov-scale">{incomplete && "已测"}峰值 {format(peak)}</span>
        : <span className="ov-empty-plot">{reason}</span>}
      {selected && <div className="ov-cursor"
        style={{ left: `${100 * (1 - (end - selected.at) / PERIOD)}%` }}>
        <span style={end - selected.at < PERIOD / 2 ? { right: 4 } : { left: 4 }}>
          {clock(observedAt - (end - selected.at))} · {showRates && selected.partial ? "部分 " : ""}
          {keys.map((k) => format(read(selected, k))).join(" / ")}
        </span>
      </div>}
    </div>
    <div className="ov-axis"><span>60 秒前</span><span>30 秒前</span><span>最近采样</span></div>
  </div>;
}
