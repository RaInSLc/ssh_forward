import type { Dispatch, SetStateAction } from "react";
import type { Action, ActiveInstance, Host, Status, Tunnel, TunnelGroup, ViewMode } from "../types";
import { accessAddress, distinctCopyAddress, presentTunnel, type TunnelPresentation } from "../tunnelPresentation";
import { formatUptime } from "../tunnelUsage";

type Props = {
  hosts: Host[];
  tunnels: Tunnel[];
  statuses: Record<string, Status>;
  statusesById?: Record<string, Status>;
  activeInstances?: ActiveInstance[];
  groups: TunnelGroup[];
  groupByHost: boolean;
  collapsedGroups: string[];
  viewMode: ViewMode;
  advancedMode: boolean;
  selectedIds: string[];
  pinnedIds: string[];
  batchBusy: boolean;
  copiedId: string | null;
  hasActiveFilter?: boolean;
  toggleGroup: (key: string) => void;
  toggleSelected: (id: string) => void;
  togglePinned: (id: string) => void;
  setSelectedIds: Dispatch<SetStateAction<string[]>>;
  runGroup: (command: "start_tunnel" | "stop_tunnel", items: Tunnel[]) => Promise<void>;
  copy: (text: string, id: string) => void;
  action: Action;
  edit: (tunnel: Tunnel) => void;
  duplicate: (tunnel: Tunnel) => void;
  remove: (name: string, id?: string) => Promise<void>;
  configGeneration?: number;
  diagnostics: (name: string, id?: string, instanceId?: number, expectedGeneration?: number) => Promise<void>;
  checkHealth: (tunnel: Tunnel, instanceId?: number) => Promise<void>;
  editHost: (host: Host) => void;
};

function Selection({ model, props }: { model: TunnelPresentation; props: Props }) {
  return <input type="checkbox" className="tunnel-selection" aria-label={`选择 ${model.tunnel.name}`}
    checked={props.selectedIds.includes(model.tunnel.id)} disabled={props.batchBusy}
    onChange={() => props.toggleSelected(model.tunnel.id)} />;
}

function PinButton({ tunnel, props }: { tunnel: Tunnel; props: Props }) {
  const pinned = props.pinnedIds.includes(tunnel.id);
  return <button
    type="button"
    className={`pin-btn ${pinned ? "active" : ""}`}
    aria-label={pinned ? `取消置顶 ${tunnel.name}` : `置顶 ${tunnel.name}`}
    aria-pressed={pinned}
    title={pinned ? "取消置顶" : "置顶到最前"}
    onClick={() => props.togglePinned(tunnel.id)}
  >{pinned ? "★" : "☆"}</button>;
}

function statusOf(props: Props, tunnel: Tunnel): Status | undefined {
  return props.statusesById ? props.statusesById[tunnel.id] : props.statuses[tunnel.name];
}

function GroupHeader({ group, props, cards = false }: { group: TunnelGroup; props: Props; cards?: boolean }) {
  const collapsed = props.groupByHost && props.collapsedGroups.includes(group.key);
  const running = group.tunnels.filter((tunnel) => statusOf(props, tunnel)?.state === "running").length;
  const active = group.tunnels.filter((tunnel) => {
    const state = statusOf(props, tunnel)?.state;
    return state === "running" || state === "starting" || state === "reconnecting";
  }).length;
  const groupIds = group.tunnels.map((tunnel) => tunnel.id);
  const selectedCount = groupIds.filter((id) => props.selectedIds.includes(id)).length;
  const allSelected = selectedCount === groupIds.length;
  const selectGroup = (checked: boolean) => {
    const groupIdSet = new Set(groupIds);
    const outsideGroup = props.selectedIds.filter((id) => !groupIdSet.has(id));
    props.setSelectedIds(checked ? [...outsideGroup, ...groupIds] : outsideGroup);
  };
  return <div className="tunnel-group-header">
    <input type="checkbox" className="tunnel-group-selection" aria-label={`全选 ${group.name}`}
      checked={allSelected} disabled={props.batchBusy}
      ref={(node) => { if (node) node.indeterminate = selectedCount > 0 && !allSelected; }}
      onChange={(event) => selectGroup(event.target.checked)} />
    <button type="button" className="tunnel-group-toggle" aria-expanded={!collapsed}
      aria-controls={cards ? `tunnel-group-cards-${group.key}` : undefined}
      onClick={() => props.toggleGroup(group.key)}>
      <span className="tunnel-group-caret">{collapsed ? "▶" : "▼"}</span>
      <strong>{group.name}</strong><span className="tunnel-group-caption">{group.caption}</span>
      <span className="tunnel-group-count">{group.tunnels.length} 条转发{running ? ` · ${running} 运行中` : ""}</span>
    </button>
    <div className="tunnel-group-quick-actions">
      <button type="button" className="btn-sm" disabled={props.batchBusy || active === group.tunnels.length}
        title={`并发启动 ${group.name} 本组所有未运行转发`}
        onClick={() => void props.runGroup("start_tunnel", group.tunnels)}>启动本组</button>
      {active > 0 && <button type="button" className="btn-sm" disabled={props.batchBusy}
        title={`并发停止 ${group.name} 本组所有运行中转发`}
        onClick={() => void props.runGroup("stop_tunnel", group.tunnels)}>停止本组</button>}
    </div>
  </div>;
}

function Route({ model, compact = false }: { model: TunnelPresentation; compact?: boolean }) {
  const address = distinctCopyAddress(model.sourceAddress, model.copyAddress)
    ? <small className="scope-hint">复制地址 · {model.copyAddress}</small> : null;
  if (compact) {
    return <><div className="table-route-cell"><span className="table-dest-desc">
      {model.sourceLabel} <code className="port-badge">{model.sourceAddress}</code>
    </span><span className="route-arrow">➔</span><span className="table-dest-desc">
        {model.targetLabel} <code>{model.targetAddress}</code>
      </span></div>{address}</>;
  }
  return <><div className="tunnel-route"><div className="route-desc">
    <span className="route-endpoint"><span>{model.sourceLabel}：</span><strong>{model.sourceAddress}</strong></span>
    <span className="route-arrow" aria-hidden="true">→</span>
    <span className="route-endpoint"><span>{model.targetLabel}：</span><strong>{model.targetAddress}</strong></span>
  </div></div>{address}</>;
}

function RuntimeMeta({ model }: { model: TunnelPresentation }) {
  const uptime = model.running ? formatUptime(model.status.startedAtMs) : "";
  const reconnects = model.status.reconnectCount ?? 0;
  if (!uptime && !reconnects) return null;
  const parts = [uptime, reconnects > 0 ? `重连 ${reconnects} 次` : ""].filter(Boolean);
  return <small className="runtime-meta">{parts.join(" · ")}</small>;
}

function StatusBadge({ model }: { model: TunnelPresentation }) {
  return <div className="status-stack">
    <span className={`status ${model.status.state}`}>{model.statusLabel}</span>
    <RuntimeMeta model={model} />
  </div>;
}

function ToggleButton({ model, props, compact = false }: {
  model: TunnelPresentation; props: Props; compact?: boolean;
}) {
  const stopping = model.canStop;
  const action = props.action;
  const instance = props.activeInstances?.find((item) => item.tunnelId === model.tunnel.id && !item.removedFromConfig);
  return <button className={`${compact ? "btn-sm " : ""}${stopping ? "btn-stop" : "btn-start"}`}
    disabled={model.stopping || (!stopping && !model.canStart)}
    onClick={() => void action(stopping ? "stop_tunnel" : "start_tunnel",
      stopping ? { id: model.tunnel.id, instanceId: instance?.instanceId, name: model.tunnel.name }
        : { id: model.tunnel.id, name: model.tunnel.name })}>
    {model.starting ? "取消启动" : model.stopping ? "停止中" : model.reconnecting ? "取消重连" : stopping ? "停止" : model.paused ? "手动重试" : "启动"}
  </button>;
}

function activeInstanceFor(props: Props, tunnel: Tunnel) {
  return props.activeInstances?.find((item) => item.tunnelId === tunnel.id && !item.removedFromConfig);
}

function displayedTunnel(props: Props, tunnel: Tunnel): TunnelPresentation {
  const configured = presentTunnel(tunnel, props.hosts, statusOf(props, tunnel));
  const run = activeInstanceFor(props, tunnel);
  if (!run || !(run.configDrift || configured.status.configDrift)) return configured;
  const kind = run.tunnelKind ?? tunnel.type;
  const remote = kind === "remote";
  const dynamic = kind === "dynamic";
  const actual = presentTunnel({
    ...tunnel, type: kind, gateway_ports: run.gatewayPorts ?? false,
  }, props.hosts, configured.status);
  const next = `下次启动 · ${configured.modeShort} · ${configured.sourceAddress} → ${configured.targetAddress}`;
  const target = run.targetHostname;
  const nodes = ["本机", run.jumpHostname, target].filter(Boolean);
  return {
    ...actual,
    sourceAddress: remote ? run.targetSummary : run.localListen,
    targetAddress: remote ? run.localListen : dynamic ? (target || "动态目标") : run.targetSummary,
    copyAddress: accessAddress(kind, remote ? run.targetSummary : run.localListen, target),
    routeChain: remote ? `${nodes.join(" <- ")}（反向回传）` : nodes.join(" -> "),
    scopeHint: remote ? "远端监听以服务端策略为准" : "当前使用运行实例的监听地址",
    status: { ...actual.status, configDrift: `${run.configDrift || actual.status.configDrift}\n${next}` },
  };
}

function UtilityActions({ model, props, compact = false }: {
  model: TunnelPresentation; props: Props; compact?: boolean;
}) {
  const instance = activeInstanceFor(props, model.tunnel);
  const runningKind = instance?.tunnelKind ?? model.tunnel.type;
  const prefix = compact ? "tbl" : "card";
  const copyId = `${prefix}-${runningKind}-${model.tunnel.id}`;
  const action = props.action;
  const copyAddress = model.copyAddress;
  const copyLabel = runningKind === "dynamic"
    ? "复制代理"
    : runningKind === "remote"
      ? copyAddress === model.sourceAddress ? "复制远端绑定地址" : "复制远端访问地址"
      : "复制地址";
  return <>
    {runningKind === "local" && <button className={compact ? "btn-sm" : undefined}
      disabled={!model.running} onClick={() => void action("open_tunnel_in_browser", {
        id: model.tunnel.id, instanceId: instance?.instanceId, name: model.tunnel.name,
      })}>
      {compact ? "打开" : "打开浏览器"}</button>}
    <button className={compact ? "btn-sm" : undefined} disabled={!model.running || !copyAddress}
      title={copyAddress ? `复制 ${copyAddress}` : "无法确定远端访问地址"} onClick={() => props.copy(copyAddress, copyId)}>
      {props.copiedId === copyId ? "✓ 已复制" : compact ? "复制" : copyLabel}</button>
  </>;
}

function ErrorDetails({ model, props, compact = false }: {
  model: TunnelPresentation; props: Props; compact?: boolean;
}) {
  const instance = activeInstanceFor(props, model.tunnel);
  const showLog = () => props.diagnostics(model.tunnel.name, model.tunnel.id,
    model.running ? instance?.instanceId : undefined, props.configGeneration);
  const drift = model.status.configDrift;
  const text = [drift, model.status.message].filter(Boolean).join("\n");
  if (!text) return null;
  if (compact) return <div className="table-error-hint">{text}
    {model.status.message && <button type="button" className="error-action-btn" onClick={() => void showLog()}>
      查看诊断日志</button>}</div>;
  return <div className="error-box"><p className="error-text">{text}</p>
    {model.status.message && <div className="error-actions"><button type="button" className="error-action-btn"
      onClick={() => void showLog()}>查看诊断日志</button>
      {model.host && <button type="button" className="error-action-btn"
        onClick={() => props.editHost(model.host!)}>去修改服务器“{model.host.name}”的设置</button>}
    </div>}</div>;
}

function TableRow({ tunnel, props }: { tunnel: Tunnel; props: Props }) {
  const model = displayedTunnel(props, tunnel);
  return <tr key={tunnel.id}><td><div className="table-title-cell"><Selection model={model} props={props} />
    <PinButton tunnel={tunnel} props={props} />
    <strong>{tunnel.name}</strong>{props.advancedMode && <span className={`mode-badge ${model.tunnel.type}`}>{model.modeShort}</span>}
    {props.advancedMode && model.tunnel.gateway_ports && <span className="mode-badge gateway">共享</span>}
  </div><ErrorDetails model={model} props={props} compact /></td>
    <td><Route model={model} compact /></td><td><StatusBadge model={model} /></td>
    <td><div className="table-actions"><UtilityActions model={model} props={props} compact />
      <ToggleButton model={model} props={props} compact />
      <button className="btn-sm" title="检查转发连通性"
        onClick={() => void props.checkHealth(tunnel, activeInstanceFor(props, tunnel)?.instanceId)}>检查</button>
      <button className="btn-sm" onClick={() => props.edit(tunnel)}>编辑</button>
      <button className="btn-sm" aria-label="创建副本" title="以该条目为模板创建新条目"
        onClick={() => props.duplicate(tunnel)}>副本</button>
      <button className="btn-sm danger-link" onClick={() => void props.remove(tunnel.name, tunnel.id)}>删除</button>
    </div></td></tr>;
}

function TunnelTable({ props }: { props: Props }) {
  return <div className="table-wrapper"><table className="tunnels-table"><thead><tr>
    <th style={{ width: "22%" }}>名称 / 模式</th><th style={{ width: "32%" }}>转发链路 / 路由</th>
    <th style={{ width: "12%" }}>状态</th><th style={{ width: "34%", textAlign: "right" }}>操作</th>
  </tr></thead><tbody>{props.groups.flatMap((group) => {
    const collapsed = props.groupByHost && props.collapsedGroups.includes(group.key);
    return [
      ...(props.groupByHost ? [<tr className="tunnel-group-row" key={`group-${group.key}`}>
        <td colSpan={4}><GroupHeader group={group} props={props} /></td></tr>] : []),
      ...(collapsed ? [] : group.tunnels.map((tunnel) => <TableRow key={tunnel.id} tunnel={tunnel} props={props} />)),
    ];
  })}</tbody></table></div>;
}

function TunnelCard({ tunnel, props }: { tunnel: Tunnel; props: Props }) {
  const model = displayedTunnel(props, tunnel);
  return <article className={`tunnel-card ${model.tunnel.type}`}><div className="tunnel-head"><div>
    <div className="tunnel-title-row"><Selection model={model} props={props} />
      <PinButton tunnel={tunnel} props={props} /><h2>{tunnel.name}</h2>
      {props.advancedMode && <span className={`mode-badge ${model.tunnel.type}`}>{model.modeLong}</span>}
      {props.advancedMode && model.tunnel.gateway_ports && <span className="mode-badge gateway">局域网共享</span>}
    </div><Route model={model} /><div className="tunnel-route-extra">
      {(model.host?.jump_host_id || activeInstanceFor(props, tunnel)?.jumpHostname) && model.routeChain && <span className="route-chain">{model.routeChain}</span>}
      {model.scopeHint && <span className="scope-hint">{model.scopeHint}</span>}
    </div></div><StatusBadge model={model} /></div>
    <ErrorDetails model={model} props={props} />
    <div className="actions actions-primary"><UtilityActions model={model} props={props} />
      <ToggleButton model={model} props={props} />
    </div>
    <div className="actions actions-secondary">
      <button title="检查转发连通性" onClick={() => void props.checkHealth(tunnel, activeInstanceFor(props, tunnel)?.instanceId)}>检查</button>
      <button onClick={() => props.edit(tunnel)}>编辑</button>
      <button title="以该条目为模板创建新条目" onClick={() => props.duplicate(tunnel)}>创建副本</button>
      <button className="danger-link actions-danger-end" onClick={() => void props.remove(tunnel.name, tunnel.id)}>删除</button>
    </div></article>;
}

function TunnelCards({ props }: { props: Props }) {
  return <div className="tunnels-grid">{props.groups.map((group) => {
    const collapsed = props.groupByHost && props.collapsedGroups.includes(group.key);
    return <section className="tunnel-group" key={group.key}>
      {props.groupByHost && <GroupHeader group={group} props={props} cards />}
      <div id={`tunnel-group-cards-${group.key}`} className="tunnel-group-cards" hidden={collapsed}>
        {!collapsed && group.tunnels.map((tunnel) => <TunnelCard key={tunnel.id} tunnel={tunnel} props={props} />)}
      </div></section>;
  })}</div>;
}

export function TunnelList(props: Props) {
  const visibleCount = props.groups.reduce((sum, group) => sum + group.tunnels.length, 0);
  const orphans = (props.activeInstances ?? []).filter((item) => item.removedFromConfig);
  return <div className={`tunnels-container view-${props.viewMode}`} inert={props.batchBusy}>
    {orphans.length > 0 && <div className="error-box" role="region" aria-label="已移除但仍在运行的实例">
      <p className="error-text"><strong>以下实例已从配置文件移除，但仍在后台运行：</strong></p>
      {orphans.map((item) => <div key={`${item.tunnelId}-${item.instanceId}`} className="actions" style={{ justifyContent: "space-between", alignItems: "center", marginTop: 6 }}>
        <span><strong>{item.name}</strong> ({item.listenEndpoint ?? item.localListen} → {item.targetEndpoint ?? item.targetSummary}) · 状态: {item.state}</span>
        <button type="button" className="btn-sm btn-stop"
          onClick={() => void props.action("stop_tunnel", { id: item.tunnelId, instanceId: item.instanceId, name: item.name })}>停止实例</button>
      </div>)}
    </div>}
    <TunnelTable props={props} /><TunnelCards props={props} />
    {!props.tunnels.length && <div className="zero"><h2>还没有创建 Tunnel</h2>
      <p>点击上方“+ 新建 Tunnel”，建立首条本地端口转发。</p></div>}
    {props.tunnels.length > 0 && visibleCount === 0 && props.hasActiveFilter && <div className="zero">
      <h2>没有匹配的转发</h2>
      <p>请调整搜索关键词或状态筛选条件。</p>
    </div>}
  </div>;
}
