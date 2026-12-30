import { useRef, useState } from "react";
import { clock, hasBusinessBytes, hasTransport, type Flow, kindLabel, rttLabel, selectSockets, size, stateLabel, type TcpOrder, type ForwardSample, type Monitor, type Series } from "../connectionMetrics";
import { accessAddress, distinctCopyAddress } from "../tunnelPresentation";
import { formatUptime } from "../tunnelUsage";
import type { Action, Snapshot, Tunnel } from "../types";
import { FlowControls, direction } from "./FlowControls";
import { availableFlow } from "./OverviewStats";
import { TrafficChart } from "./TrafficChart";

const auth = { private_key: "私钥", password: "密码", ssh_agent: "SSH Agent" };
const policies = { accept_new: "首次登记，变更拒绝", strict: "严格校验", insecure: "未校验主机密钥" };
const roles = { listener: "监听", service: "业务", transport: "SSH 传输", probe: "健康探测" };

type Props = {
  item: ForwardSample;
  monitor: Monitor;
  snapshot: Snapshot | null;
  configUnavailable: boolean;
  busy: boolean;
  action: Action;
  refresh: () => Promise<void>;
  stale: boolean;
  initialFlow: Flow | null;
  diagnostics: (name: string, id?: string, instanceId?: number, generation?: number) => Promise<void>;
  checkHealth: (tunnel: Tunnel, instanceId?: number) => Promise<void>;
};

function TrustEvidence({ item }: { item: ForwardSample }) {
  if (item.status.state !== "running") return null;
  if (item.policy === "insecure") return <p className="ov-issue">此实例未验证主机身份，不会登记新指纹。</p>;
  const hops = [
    ...(item.jump ? [{ title: "跳板 A", record: item.records?.jump }] : []),
    { title: item.jump ? "目标机 B" : "SSH 主机", record: item.records?.target },
  ];
  const count = hops.filter((h) => h.record).length;
  return <details className="ov-trust">
    <summary>主机指纹 · 已匹配 {count} / {hops.length} 个节点</summary>
    {hops.map(({ title, record }) => <div key={title}>
      <b>{title}</b>
      {record ? <>
        <span>{record.added ? "本次登记" : "已有记录"} · {record.algorithm}</span>
        <code>{record.fingerprint}</code>
      </> : <span>没有唯一匹配的明文主机记录</span>}
    </div>)}
    <p>来源为本次启动使用的 known_hosts 副本。仅列出能唯一匹配的普通公钥，不能据此断定协商使用了哪把密钥。</p>
  </details>;
}

function Route({ item }: { item: ForwardSample }) {
  const remote = item.kind === "remote";
  const dynamic = item.kind === "dynamic";
  const hop = (title: string, node: ForwardSample["jump"]) => node && ({
    title, label: node.endpoint, hint: `配置认证 · ${auth[node.auth]}`,
  });
  const a = hop("跳板 A", item.jump);
  const b = hop(item.jump ? "目标机 B" : "SSH 主机", item.destination);
  const nodes = [
    { title: remote ? "远端绑定" : dynamic ? "本机代理" : "本机监听", label: item.listen,
      hint: remote ? "服务端决定实际范围" : item.gateway ? "允许共享" : "入口地址" },
    ...(remote ? [b, a] : [a, b]),
    { title: remote ? "本机服务" : dynamic ? "代理出口" : "远端服务",
      label: dynamic ? "按请求动态选择" : item.target,
      hint: dynamic ? "不记录目标域名" : remote ? "由本机连接" : "从目标机访问" },
  ].filter((node) => node !== null);
  return <div className="ov-card ov-path">
    <div className="ov-line"><h2>{item.instanceId === null ? "配置链路" : "实例链路"}</h2>
      <span className={item.policy === "insecure" ? "ov-issue" : "ov-muted"}>指纹策略 · {policies[item.policy]}</span>
    </div>
    <div className="ov-nodes">{nodes.map((node, i) => <div key={node.title} className="ov-node">
      <span>{i > 0 && <i aria-hidden="true">→</i>}{node.title}</span>
      <code>{node.label}</code><small>{node.hint}</small>
    </div>)}</div>
    <TrustEvidence item={item} />
    <div className="ov-explain">
      {remote ? item.status.state === "running"
        ? "SSH 已确认远端绑定。本机出站连接数不能代表远端访客数，外部可达性需另行验证。"
        : "反向转发由远端监听，经 SSH 回传至本机目标。"
        : dynamic ? "业务连接显示客户端到 SOCKS5 代理这一段，流量含协商数据。"
          : "显示本机入口及 SSH 路由。监听就绪无法证明目标应用已响应。"}
    </div>
  </div>;
}

function TcpTable({ item, series }: { item: ForwardSample; series: Series }) {
  const [role, setRole] = useState("");
  const [query, setQuery] = useState("");
  const [order, setOrder] = useState<TcpOrder>("default");
  const sockets = selectSockets(series.sockets, role, query, order);
  const traffic = sockets.some((s) => s.amount !== null);
  const quality = sockets.some((s) => s.rttMs != null || s.rttUs != null ||
    s.retransmits != null || s.retransmittedBytes != null);
  const hasDirect = sockets.some((s) => s.byteSource === "ssh");
  const pathNote = sockets.find((s) => s.pathNote)?.pathNote;
  const dataNote = sockets.find((s) => s.dataNote)?.dataNote;
  return <div className="ov-card ov-sockets">
    <div className="ov-line ov-socket-tools"><h2>TCP 明细 · {sockets.length}</h2>
      <input type="search" aria-label="搜索 TCP 连接" value={query}
        onChange={(event) => setQuery(event.target.value)} placeholder="地址、状态或 PID" />
      <select aria-label="TCP 连接角色" value={role} onChange={(e) => setRole(e.target.value)}>
        <option value="">全部角色</option>
        {Object.entries(roles).map(([v, title]) => <option value={v} key={v}>{title}</option>)}
      </select>
      <select aria-label="TCP 排序" value={order} onChange={(e) => setOrder(e.target.value as TcpOrder)}>
        <option value="default">默认顺序</option>
        <option value="speed" disabled={!traffic}>速率最高</option>
        <option value="rtt" disabled={!quality}>RTT 最高</option>
        <option value="newest">最新发现</option>
      </select>
    </div>
    {sockets.length > 0 ? <div className="ov-scroll" tabIndex={0} role="region" aria-label="TCP 连接表">
      <table><thead><tr>
        <th>角色 · 状态</th><th>本机 / 对端</th>
        {traffic && <><th>↑ / ↓ 速率</th><th>↑ / ↓ 累计</th></>}
        {quality && <th>RTT / 重传</th>}<th>PID / 首次发现</th>
      </tr></thead>
      <tbody>{sockets.map((s) => <tr key={s.key}>
        <td><b>{roles[s.role]}</b> · {s.family}<small>{s.state}</small></td>
        <td><code>{s.local}</code><small>{s.peer ? `${s.role === "service" && item.kind !== "remote" ? "←" : "→"} ${s.peer}` : "等待连接"}</small></td>
        {(traffic || quality) && !s.amount && s.rttUs == null && s.rttMs == null &&
          s.retransmits == null && s.retransmittedBytes == null ?
          <td className="ov-unavailable" colSpan={(traffic ? 2 : 0) + (quality ? 1 : 0)}
            title={s.dataNote || s.pathNote || undefined}>
            {s.role === "listener" ? "监听端口" : s.role === "probe" ? "探测已排除" :
              s.state !== "ESTABLISHED" ? "连接未建立或已关闭" : "系统未提供统计"}
          </td> : <>
        {traffic && <><td title={s.dataNote ?? "按连续样本计算"}>{size(s.rate?.up, true)}<small>{size(s.rate?.down, true)}</small></td>
        <td title={s.dataNote ?? (s.byteSource === "ssh" ? "直连 SSH 字节" : undefined)}>
          {size(s.amount?.sent)}<small>{size(s.amount?.received)}</small></td></>}
        {quality && <td title={s.pathNote ?? undefined}>{rttLabel(s)}
          <small>{s.retransmittedBytes != null ? size(s.retransmittedBytes) :
            s.retransmits != null ? `${s.retransmits} 段` : "—"}</small></td>}
        </>}
        <td>{s.pid}<small>{clock(s.firstSeen)}</small></td>
      </tr>)}</tbody></table>
    </div> : <p className="ov-muted">{item.note ?? (item.serviceCount === null
      ? "未取得可归属的连接表" : "当前没有符合条件的 TCP 连接")}</p>}
    {item.truncated > 0 && <p className="ov-issue">还有 {item.truncated} 条连接未展开，速率仅覆盖已采样部分。</p>}
    {item.otherCount > 0 && <p className="ov-muted">进程树内另有 {item.otherCount} 条角色不明的连接，未计入汇总。</p>}
    {(dataNote || pathNote) && <p className="ov-muted">{hasDirect ? "部分连接 · " : ""}
      {dataNote && dataNote === pathNote ? `字节、RTT 与重传 · ${dataNote}。` :
        <>{dataNote && `字节 · ${dataNote}。`}{pathNote && `RTT 与重传 · ${pathNote}。`}</>}</p>}
    <div className="ov-explain">仅业务 ESTABLISHED 计入顶部连接数。监听、探测和 SSH 传输单列。
      {traffic && "业务 ↑ 发往服务，↓ 来自服务。系统 TCP 字节含重传，SSH 计量不含 TCP 重传。"}
      {quality && "RTT 只反映该 TCP 段，重传按所示段数或字节数解读。"}</div>
  </div>;
}

export function ConnectionDetail(props: Props) {
  const { item, monitor, snapshot, busy, action, configUnavailable } = props;
  const tcpSection = useRef<HTMLDivElement>(null);
  const [message, setMessage] = useState("");
  const [pending, setPending] = useState(false);
  const { sample } = monitor;
  const series = monitor.series.get(item.id)!;
  const [userFlow, setFlow] = useState(props.initialFlow);
  const flow = availableFlow([item], userFlow);
  const ssh = flow === "ssh";
  const [up, down] = direction(ssh);
  const { latest, points } = ssh ? series.ssh : series;
  const total = ssh ? series.ssh.amount : series.total;
  const bytes = ssh ? hasTransport(item) : hasBusinessBytes(item);
  const prefix = !ssh && latest.partial && latest.measured ? "部分 " : "";
  const configured = snapshot?.config.tunnels.find((t) => t.id === item.id);
  const running = item.status.state === "running";
  const host = item.destination?.endpoint.replace(/:\d+$/, "");
  const address = accessAddress(item.kind, item.listen, host);
  const working = busy || pending;
  const unsafeToProbe = working || props.stale;
  const events = monitor.events.filter((e) => e.id === item.id).slice(0, 15);
  const stop = async () => {
    if (item.instanceId === null || working) return;
    setPending(true);
    try {
      const problem = await action("stop_tunnel", {
        id: item.id, name: item.name, instanceId: item.instanceId, expectedStopEpoch: snapshot?.stopEpoch,
      });
      setMessage(problem || "已停止该实例");
      await props.refresh();
    } finally { setPending(false); }
  };
  const reason = !running ? "当前没有运行实例" : item.note ||
    (bytes ? "等待连续采样" : item.serviceCount === null ? "当前无法确认 TCP 归属" :
      item.serviceCount === 0 ? "暂无已建立的业务连接" : "当前无法读取业务字节");
  return <>
    <div className="ov-card ov-detail-head">
      <div className="ov-line">
        <span className={`ov-kind ${item.kind}`}>{kindLabel[item.kind]}</span>
        <h2>{item.name}</h2>
        <span className={`ov-state ${item.status.state}`}>{stateLabel[item.status.state]}</span>
      </div>
      <div className="ov-meta">
        <span>实例 {item.instanceId === null ? "—" : `#${item.instanceId}`}</span>
        <span>{item.source ?? "未启动"}</span>
        <span>SSH PID {item.pid ?? "—"}</span>
        {running && <span>{formatUptime(item.status.startedAtMs)}</span>}
        <span>重连 {item.status.reconnectCount ?? 0} 次</span>
        <span>修订 {sample.configGeneration}</span>
      </div>
      {item.status.configDrift && <p className="ov-warning">{item.status.configDrift}
        {item.planned && <><br />下次启动 · {item.planned}</>}</p>}
      {(item.status.message || item.note) && <p className="ov-warning">{item.status.message || item.note}</p>}
      <div className="ov-tools">
        {running && <button onClick={() => tcpSection.current?.scrollIntoView({ block: "start" })}>查看 TCP</button>}
        <button title={address ? `复制 ${address}` : "无法确定远端访问地址"} onClick={async () => {
          try { await navigator.clipboard.writeText(address); setMessage("已复制入口地址"); }
          catch { setMessage(`复制失败，请手动复制 ${address}`); }
        }} disabled={!running || props.stale || !address}>复制入口</button>
        <button disabled={unsafeToProbe || configUnavailable || !configured || !running}
          onClick={() => configured && void props.checkHealth(configured, item.instanceId ?? undefined)}>检查链路</button>
        <button disabled={unsafeToProbe || (!running && (configUnavailable || item.removed))}
          onClick={() => void props.diagnostics(item.name, item.id, running ? item.instanceId ?? undefined : undefined,
            sample.configGeneration)}>诊断日志</button>
        {item.instanceId !== null && <button className="ov-stop" disabled={working || item.status.state === "stopping"}
          onClick={() => void stop()}>停止实例</button>}
        {distinctCopyAddress(item.listen, address) && <code className="ov-access">复制地址 · {address}</code>}
        {message && <span role="status">{message}</span>}
      </div>
    </div>
    <Route item={item} />
    {running && <>
      {!hasTransport(item) && item.transportNote &&
        <div className="ov-info">SSH 传输未计量 · {item.transportNote}。业务 TCP 由系统单独提供。</div>}
      {hasTransport(item) && <div className="ov-info ov-scope">
        <FlowControls flow={flow} change={setFlow} />
        <span>{ssh ? item.jump ? "跳板代理 ⇄ 目标机 B" : "本机 ⇄ SSH 目标机" : "客户端 ⇄ 服务"}</span>
      </div>}
      {bytes || total ? <div className="ov-summary compact">
        <div className="ov-metric"><span>业务 TCP</span><strong>{item.serviceCount ?? "—"}</strong></div>
        <div className="ov-metric blue"><span>↑ {prefix}{up}</span>
          <strong>{latest.measured ? size(latest.up, true) : bytes ? "采样中" : "暂无数据"}</strong>
          <small>{ssh ? "累计" : "已测"} {size(total?.sent)}</small></div>
        <div className="ov-metric green"><span>↓ {prefix}{down}</span>
          <strong>{latest.measured ? size(latest.down, true) : bytes ? "采样中" : "暂无数据"}</strong>
          <small>{ssh ? "累计" : "已测"} {size(total?.received)}</small></div>
        <div className="ov-metric"><span>{ssh ? "计量来源" : "可测速 / 已建立"}</span>
          <strong>{ssh ? item.jump ? "跳板 SSH" : "直连 SSH" :
            `${latest.measured} / ${item.serviceCount ?? "—"}`}</strong><small>从 {clock(series.since)} 观测</small></div>
      </div> : <div className="ov-info ov-count-only"><strong>业务 TCP · {item.serviceCount ?? "—"}</strong>
        <span>{reason}</span></div>}
      {points.some((p) => p.count !== null || p.measured) &&
        <TrafficChart key={flow} ssh={ssh} points={points} observedAt={sample.observedAt} reason={reason} />}
      {(bytes || !!total) && <div className="ov-foot">{ssh
        ? `累计从本次实例启动开始，含 SSH 握手、加密和保活开销，不与业务流量相加。${item.kind === "remote" ? "反向转发时，本机通过 SSH 接收请求、发回响应。" : ""}`
        : "只累计本页观测的有效增量，可能漏掉短连接。"}</div>}
      <div ref={tcpSection}><TcpTable item={item} series={series} /></div>
    </>}
    <div className="ov-card ov-events">
      <h2>本次观测记录</h2>
      {events.map((event, i) => <div key={i}><time>{clock(event.at)}</time>
        <b>{event.state}</b><span>{event.detail}</span></div>)}
    </div>
  </>;
}
