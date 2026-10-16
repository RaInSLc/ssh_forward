import type { Host, Theme, ViewMode } from "../types";

export function Sidebar({ hosts, advancedMode, notice, supervisor, scheduler, path, version, openHost, openSettings, openAbout }: {
  hosts: Host[]; advancedMode: boolean; notice: string; path?: string; version: string;
  supervisor?: { state: "running" | "stopped" | "failed"; message?: string };
  scheduler?: { active: number; pending: number; limit: number };
  openHost: (host?: Host) => void; openSettings: () => void; openAbout: () => void;
}) {
  return <aside>
    <div className="brand"><span>SF</span><div><strong>SSH Forward</strong>
      <small>{advancedMode ? "专业进阶版 (已开启高级设置)" : "本地端口转发客户端"}</small>
    </div></div>
    <div className="sidebar-section-header"><p className="eyebrow">HOSTS / 服务器列表</p>
      <button className="icon-btn" aria-label="添加服务器" title="添加服务器" onClick={() => openHost()}>+</button>
    </div>
    <div className="host-list">{hosts.map((host) => <button className="host-row" key={host.id} onClick={() => openHost(host)}>
      <i aria-hidden="true" className={host.enabled ? undefined : "disabled"}></i>
      <span><b>{host.name}</b><small>{host.username}@{host.hostname}:{host.port}</small>
      {advancedMode && host.jump_host_id && <span className="mini-badge">跳板机</span>}</span>
    </button>)}
    {!hosts.length && <div className="empty-sidebar">点击下方按钮添加首个 SSH 服务器</div>}</div>
    <button className="outline add-host-btn" onClick={() => openHost()}>+ 添加服务器</button>
    <button className="settings-link-btn" onClick={openSettings}>全局网络与保活设置</button>
    <footer><span>{notice}</span>{supervisor && supervisor.state !== "running" &&
      <span className="supervisor-warning">自动重连服务：{supervisor.state === "failed" ? `异常${supervisor.message ? `：${supervisor.message}` : ""}` : "已停止"}</span>}
      {scheduler && (scheduler.active > 0 || scheduler.pending > 0) &&
        <span>自动任务：活跃 {scheduler.active}/{scheduler.limit} · 等待 {scheduler.pending}</span>}
      <span className="config-path" title={path}>配置文件：{path ?? "加载中..."}</span>
      <button className="about-link" onClick={openAbout}>关于 SSH Forward v{version}</button>
    </footer>
  </aside>;
}

export function WorkspaceHeader({ advancedMode, viewMode, groupByHost, theme, hasHosts,
  toggleAdvanced, toggleView, toggleGroup, toggleTheme, openTunnel }: {
  advancedMode: boolean; viewMode: ViewMode; groupByHost: boolean; theme: Theme; hasHosts: boolean;
  toggleAdvanced: () => void; toggleView: () => void; toggleGroup: () => void;
  toggleTheme: () => void; openTunnel: () => void;
}) {
  return <header><div><p className="eyebrow">
    {advancedMode ? "FORWARDS & PROXY / 进阶转发与代理" : "LOCAL FORWARDS / 本地端口转发"}
  </p><h1>转发控制台</h1></div><div className="header-actions">
    <button className={`mode-toggle-btn ${advancedMode ? "active" : ""}`} onClick={toggleAdvanced}>
      {advancedMode ? "高级模式：已开启" : "开启高级设置"}</button>
    <button className="view-toggle-btn" onClick={toggleView}>{viewMode === "grid" ? "切换表格" : "切换卡片"}</button>
    <button className={`view-toggle-btn ${groupByHost ? "active" : ""}`} onClick={toggleGroup}
      aria-pressed={groupByHost}>{groupByHost ? "已分组" : "分组"}</button>
    <button className="theme-toggle" onClick={toggleTheme}>{theme === "light" ? "夜间" : "日间"}</button>
    <button className="primary" disabled={!hasHosts} onClick={openTunnel}>
      {advancedMode ? "+ 新建 Tunnel / 代理" : "+ 新建 Tunnel"}</button>
  </div></header>;
}
