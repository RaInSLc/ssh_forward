import { useEffect, useRef, useState } from "react";
import {
  clock, hasBusinessBytes, hasClients, hasTransport, isRunning, kindLabel, needsAttention, selectRows, size, stateLabel,
  type Flow, type ForwardSample, type Point, type Series,
} from "../connectionMetrics";
import type { Action, Snapshot, Tunnel } from "../types";
import { useConnectionOverview } from "../hooks/useConnectionOverview";
import { direction } from "./FlowControls";
import { OverviewStats, availableFlow } from "./OverviewStats";
import { formatUptime } from "../tunnelUsage";
import { ConnectionDetail } from "./ConnectionDetail";

type Props = {
  snapshot: Snapshot | null;
  action: Action;
  busy: boolean;
  configUnavailable: boolean;
  diagnostics: (name: string, id?: string, instanceId?: number, generation?: number) => Promise<void>;
  checkHealth: (tunnel: Tunnel, instanceId?: number) => Promise<void>;
  toggleTheme: () => void;
  dark: boolean;
};

function RatePair({ point, ssh, item }: { point: Point; ssh: boolean; item: ForwardSample }) {
  const [up, down] = direction(ssh);
  if (!point.measured) {
    const label = !isRunning(item) ? "未运行" : (ssh ? hasTransport(item) : hasBusinessBytes(item))
      ? "采样中" : !ssh && item.serviceCount === 0 ? "无连接" : "不可测";
    return <span className="ov-muted" title={ssh ? item.transportNote : undefined}>{label}</span>;
  }
  const partial = !ssh && point.partial;
  return <span className="ov-rates" title={partial ? "仅部分业务连接可测速" : undefined}>
    <span title={up}><b>↑</b>{partial && "≥ "}{size(point.up, true)}</span>
    <span title={down}><b>↓</b>{partial && "≥ "}{size(point.down, true)}</span>
  </span>;
}

function OverviewRow({ item, series, choose, ssh, rates }: {
  item: ForwardSample; series: Series; choose: () => void; ssh: boolean; rates: boolean;
}) {
  const issue = item.status.configDrift || item.status.message || item.note;
  const running = isRunning(item);
  return <button type="button" className="ov-item" onClick={choose}
    aria-label={`查看连接详情 ${item.name}`}>
    <span className="ov-ident"><span className="ov-item-name">
      <span className={`ov-kind ${item.kind}`}>{kindLabel[item.kind]}</span>
      <strong title={item.name}>{item.name}</strong>
    </span>
      <span title={[item.jump?.endpoint, item.destination?.endpoint].filter(Boolean).join(" → ")}>
        {item.jump && `${item.jump.endpoint} → `}{item.destination?.endpoint || "服务器不可用"}
      </span>
      {issue && <span className="ov-issue" title={issue}>{item.removed ? "配置已移除 · " : ""}{issue}</span>}
    </span>
    <span className="ov-route">
      <code title={item.listen}>{item.kind === "remote" && (item.jump ? "B · " : "远端 · ")}{item.listen}</code>
      <code title={item.target}>→ {item.target}</code>
    </span>
    <span className={`ov-state ${item.status.state}`}>{stateLabel[item.status.state]}</span>
    <span className={`ov-tcp-count ${hasClients(item) ? "in-use" : ""}`}
      title={item.note ?? "已建立的业务连接"}>{running ? item.serviceCount ?? "—" : "—"}</span>
    {rates ? <RatePair point={ssh ? series.ssh.latest : series.latest} ssh={ssh} item={item} />
      : <span className="ov-duration">{running ? formatUptime(item.status.startedAtMs)?.replace(/^已运行\s*/, "") || "刚启动" : "未运行"}</span>}
    <span className="ov-chevron" aria-hidden="true">›</span>
  </button>;
}

export function ConnectionOverview(props: Props) {
  const { monitor, paused, setPaused, refresh, busy, error } = useConnectionOverview(props.snapshot?.configEpoch);
  const [userFlow, setFlow] = useState<Flow | null>(null);
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState("");
  const [state, setState] = useState("running");
  const [order, setOrder] = useState("clients");
  const [compact, setCompact] = useState(() => window.innerHeight < 630);
  const [chartChoice, setChartChoice] = useState<boolean | null>(null);
  const showTrend = chartChoice ?? !compact;
  useEffect(() => {
    const resize = () => setCompact(window.innerHeight < 630);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const [selected, setSelected] = useState<{ id: string; instance: number | null } | null>(null);
  const area = useRef<HTMLElement>(null);
  const scroll = useRef(0);
  const lastButton = useRef<HTMLElement | null>(null);
  const sample = monitor?.sample;
  const item = sample?.items.find((x) => x.id === selected?.id);

  useEffect(() => {
    if (area.current) area.current.scrollTop = selected ? 0 : scroll.current;
    if (selected) area.current?.querySelector<HTMLButtonElement>(".ov-back")?.focus({ preventScroll: true });
    else lastButton.current?.focus({ preventScroll: true });
  }, [selected]);

  const items = sample?.items ?? [];
  const rows = selectRows(items, query, kind, state);
  const flow = availableFlow(rows, userFlow);
  const ssh = flow === "ssh";
  const rates = rows.some(ssh ? hasTransport : hasBusinessBytes);
  const scopes = [
    ["running", "运行中", items.filter(isRunning).length],
    ["connected", "有连接", items.filter(hasClients).length],
    ["attention", "需关注", items.filter(needsAttention).length],
    ["", "全部", items.length],
  ] as const;
  const allStates = !["running", "connected", "attention"].includes(state);
  const filtered = Boolean(query || kind || state !== "running" || order !== "clients");
  const reset = () => {
    setQuery(""); setKind(""); setState("running"); setOrder("clients"); setFlow(null);
  };
  const speed = (row: ForwardSample) => {
    const series = monitor?.series.get(row.id);
    const point = ssh ? series?.ssh.latest : series?.latest;
    return point?.measured ? point.up + point.down : -1;
  };
  const effectiveOrder = !rates && order === "speed" ? "clients" : order;
  if (effectiveOrder === "name") rows.sort((a, b) => a.name.localeCompare(b.name, "zh-CN", { numeric: true }));
  else if (effectiveOrder === "speed") rows.sort((a, b) => speed(b) - speed(a));
  else if (effectiveOrder === "clients" && state !== "attention") {
    rows.sort((a, b) => Number(isRunning(b)) - Number(isRunning(a)) ||
      (b.serviceCount ?? -1) - (a.serviceCount ?? -1));
  }
  const offline = props.configUnavailable || (Boolean(sample) && sample?.configGeneration !== props.snapshot?.configGeneration);
  const open = (row: ForwardSample) => {
    scroll.current = area.current?.scrollTop ?? 0;
    lastButton.current = document.activeElement as HTMLElement;
    setSelected({ id: row.id, instance: row.instanceId });
  };
  return <section className="workspace ov-workspace" ref={area} aria-label="连接总览工作区">
    <div className="ov-page">
      <div className="ov-toolbar">
        <div>
          {selected ? <button className="ov-back" onClick={() => setSelected(null)}>‹ 返回总览</button>
            : null}
          <h1>{selected ? "连接详情" : "连接总览"}</h1>
        </div>
        <div className="ov-tools">
          <span className={`ov-live ${paused || error ? "idle" : ""}`}>
            {paused ? "已暂停" : error ? "上次采样" : "实时"}
            {sample && ` · ${clock(sample.observedAt)}`}
          </span>
          <button onClick={() => setPaused(!paused)}>{paused ? "继续采样" : "暂停采样"}</button>
          <button onClick={() => void refresh()} disabled={busy}>刷新</button>
          <button onClick={props.toggleTheme}>{props.dark ? "日间" : "夜间"}</button>
        </div>
      </div>
      {error && <p role="alert" className="ov-warning">未能刷新 · {error}。{sample && "下方保留上次采样结果。"}</p>}
      {offline && <p className="ov-warning">配置暂未同步，以下信息来自运行实例和最近有效配置。仍可按实例停止。</p>}
      {sample?.warnings.map((warning) => <p className="ov-warning" key={warning}>{warning}</p>)}
      {!sample || !monitor ? !error && <p role="status">正在读取转发与 TCP 连接…</p> :
        selected ? !item || item.instanceId !== selected.instance
          ? <div className="ov-card ov-empty"><h2>原实例已结束或发生切换</h2>
            <p>为避免对新实例执行旧操作，请重新选择连接。</p>
            {item && <button onClick={() => setSelected({ id: item.id, instance: item.instanceId })}>查看最新状态</button>}
          </div>
          : <ConnectionDetail key={JSON.stringify(selected)} item={item} monitor={monitor}
            {...props} configUnavailable={offline} busy={props.busy}
            stale={!!error || !!item.note || paused} initialFlow={userFlow}
            refresh={refresh} />
        : <>
          <div className="ov-switches" role="group" aria-label="查看范围">
            {scopes.map(([key, title, count]) => <button key={key}
              aria-pressed={key ? key === state : allStates} onClick={() => setState(key)}>
              {title}<span>{count}</span>
            </button>)}
            {rows.some(isRunning) && <button className="ov-collapse" aria-expanded={showTrend}
              onClick={() => setChartChoice(!showTrend)}>
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="M2 2v12h12M4 10l3-4 3 2 4-5" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
              </svg>
              {showTrend ? "收起趋势" : "展开趋势"}
            </button>}
          </div>
          <OverviewStats showTrend={showTrend} monitor={monitor} rows={rows} flow={flow} change={setFlow}
            state={state} kind={kind} search={!!query.trim()} />
          <div className="ov-filter">
            <input type="search" aria-label="搜索转发连接" placeholder="搜索名称、主机、端口或 PID"
              value={query} onChange={(e) => setQuery(e.target.value)} />
            <select value={kind} aria-label="按转发类型筛选" onChange={(e) => setKind(e.target.value)}>
              <option value="">全部类型</option>
              {Object.entries(kindLabel).map(([v, label]) => <option key={v} value={v}>{label}</option>)}
            </select>
            {allStates && <select value={state} aria-label="按连接状态筛选" onChange={(e) => setState(e.target.value)}>
              <option value="">全部状态</option>
              {Object.entries(stateLabel).map(([v, label]) => <option key={v} value={v}>{label}</option>)}
            </select>}
            <select value={effectiveOrder} aria-label="转发排序"
              onChange={(e) => setOrder(e.target.value)}>
              <option value="clients">{state === "attention" ? "异常优先" : "连接数优先"}</option>
              {rates && <option value="speed">速率优先</option>}
              <option value="name">按名称</option>
            </select>
            {filtered && <button onClick={reset}>重置</button>}
          </div>
          <div className="ov-card ov-list">
            {rows.length > 0 && <div className="ov-head"><span>转发 · {rows.length}</span><span>监听 → 目标</span>
              <span>状态</span><span>TCP</span>
              <span>{rates ? ssh ? "SSH 速率" : "业务速率" : "运行时长"}</span><span /></div>}
            {rows.map((row) => <OverviewRow key={row.id} item={row} ssh={ssh} rates={rates}
              series={monitor.series.get(row.id)!} choose={() => open(row)} />)}
            {!rows.length && <div className="ov-empty" role="status">
              {!items.length ? "还没有配置转发。可在转发控制台创建。" :
                query || kind ? "当前范围没有匹配的转发，请调整筛选条件。" :
                  state === "running" ? "当前没有运行中的转发" :
                    state === "connected" ? "当前没有观测到已建立的业务连接" :
                      state === "attention" ? "当前没有需要关注的转发" : "当前状态下没有转发"}
              {state === "running" && !!items.length && !query && !kind &&
                <div><button onClick={() => setState("")}>查看全部配置</button></div>}
            </div>}
          </div>
          {rows.length > 0 && <p className="ov-foot">汇总跟随筛选 · 约每 1.5 秒采样 · 点选转发可查看链路与 TCP 明细</p>}
        </>}
    </div>
  </section>;
}
