import type { Host, Theme, ViewMode } from "../types";
import type { SortMode } from "../tunnelUsage";

export function Sidebar({ hosts, overview, switchView, advancedMode, supervisor, scheduler, path, version, hasUpdate,
  openHost, openHostTerminal, openHostSftp, sftpUnavailable, openSettings, openAbout }: {
  overview: boolean; switchView: (value: boolean) => void;
  hosts: Host[]; advancedMode: boolean; notice: string; path?: string; version: string; hasUpdate?: boolean;
  supervisor?: { state: "running" | "stopped" | "failed"; message?: string };
  scheduler?: { active: number; pending: number; limit: number };
  openHostSftp: (host: Host) => void; sftpUnavailable: boolean;
  openHost: (host?: Host) => void; openHostTerminal: (host: Host) => Promise<void>;
  openSettings: () => void; openAbout: () => void;
}) {
  return <aside>
    <div className="brand"><span>SF</span><div><strong>SSH Forward</strong>
      <small>{advancedMode ? "专业进阶版 (已开启高级设置)" : "本地端口转发客户端"}</small>
    </div></div>
    <nav className="sf-nav" aria-label="工作区">
      <button aria-current={!overview ? "page" : undefined} onClick={() => switchView(false)}>
        <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 6h14m-4-4 4 4-4 4m4 4H3m4-4-4 4 4 4" /></svg>
        转发控制台
      </button>
      <button aria-current={overview ? "page" : undefined} onClick={() => switchView(true)}>
        <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M2 11h4l2-7 4 12 2-7 1 2h3" /></svg>
        连接总览
      </button>
    </nav>
    <div className="sidebar-section-header"><p className="eyebrow">HOSTS / 服务器列表</p>
      <button className="icon-btn" aria-label="添加服务器" title="添加服务器" onClick={() => openHost()}>+</button>
    </div>
    <div className="host-list">{hosts.map((host) => {
      const jump = hosts.find((item) => item.id === host.jump_host_id);
      const sftpBlock = !host.enabled ? "服务器已禁用"
        : sftpUnavailable ? "等待配置加载完成"
        : host.jump_host_id && !jump?.enabled ? "跳板机不存在或已禁用" : "";
      return <div className="host-row-item" key={host.id}>
        <button className="host-row" onClick={() => openHost(host)}>
          <i aria-hidden="true" className={host.enabled ? undefined : "disabled"}></i>
          <span><b id={`host-name-${host.id}`}>{host.name}</b><small>{host.username}@{host.hostname}:{host.port}</small>
          {advancedMode && host.jump_host_id && <span className="mini-badge">跳板机</span>}</span>
        </button>
        <div className="host-actions" role="group" aria-label={`${host.name} 的连接方式`}>
          <button type="button" className="host-terminal-btn"
            title={host.enabled ? `在系统终端中 SSH 连接 ${host.name}` : "服务器已禁用"}
            disabled={!host.enabled} onClick={() => void openHostTerminal(host)}>终端</button>
          <button type="button" className="host-terminal-btn"
            aria-describedby={`host-name-${host.id}`} disabled={Boolean(sftpBlock)}
            title={sftpBlock || `打开内置 SFTP 文件管理器 · ${host.name}${jump ? `（经 ${jump.name}）` : ""}`}
            onClick={() => void openHostSftp(host)}>SFTP</button>
        </div>
      </div>;
    })}
    {!hosts.length && <div className="empty-sidebar">点击下方按钮添加首个 SSH 服务器</div>}</div>
    <button className="outline add-host-btn" onClick={() => openHost()}>+ 添加服务器</button>
    <button className="settings-link-btn" onClick={openSettings}>全局网络与保活设置</button>
    <footer>{supervisor?.state === "running" && supervisor.message &&
      <span className="supervisor-warning">{supervisor.message}</span>}
      {supervisor && supervisor.state !== "running" &&
      <span className="supervisor-warning">自动重连服务：{supervisor.state === "failed" ? `异常${supervisor.message ? `：${supervisor.message}` : ""}` : "已停止"}</span>}
      {scheduler && (scheduler.active > 0 || scheduler.pending > 0) &&
        <span>自动任务：活跃 {scheduler.active}/{scheduler.limit} · 等待 {scheduler.pending}</span>}
      <span className="config-path" title={path}>配置文件：{path ?? "加载中..."}</span>
      <button className="about-link" onClick={openAbout}>关于 SSH Forward v{version}
        {hasUpdate && <span className="update-dot-badge">有新版本</span>}
      </button>
    </footer>
  </aside>;
}

export function WorkspaceHeader({ advancedMode, viewMode, groupByHost, sortMode, theme, hasHosts,
  toggleAdvanced, toggleView, toggleGroup, toggleSort, toggleTheme, openTunnel }: {
  advancedMode: boolean; viewMode: ViewMode; groupByHost: boolean; sortMode: SortMode; theme: Theme; hasHosts: boolean;
  toggleAdvanced: () => void; toggleView: () => void; toggleGroup: () => void;
  toggleSort: () => void; toggleTheme: () => void; openTunnel: () => void;
}) {
  return <header><div><p className="eyebrow">
    {advancedMode ? "FORWARDS & PROXY / 进阶转发与代理" : "LOCAL FORWARDS / 本地端口转发"}
  </p><h1>转发控制台</h1></div><div className="header-actions">
    <button className={`mode-toggle-btn ${advancedMode ? "active" : ""}`} aria-pressed={advancedMode}
      title={advancedMode ? "关闭高级设置" : "显示代理、反向转发与高级参数"} onClick={toggleAdvanced}>
      {advancedMode ? "高级模式：已开启" : "开启高级设置"}</button>
    <button className="view-toggle-btn" title={viewMode === "grid" ? "切换到表格视图" : "切换到卡片视图"}
      onClick={toggleView}>{viewMode === "grid" ? "切换表格" : "切换卡片"}</button>
    <button className={`view-toggle-btn ${groupByHost ? "active" : ""}`} onClick={toggleGroup}
      title={groupByHost ? "取消按服务器分组" : "按服务器分组"}
      aria-pressed={groupByHost}>{groupByHost ? "已分组" : "分组"}</button>
    <button className={`view-toggle-btn ${sortMode === "frequent" ? "active" : ""}`} onClick={toggleSort}
      title={sortMode === "frequent" ? "当前按常用在前排序，点击切换为配置顺序" : "当前按配置顺序排序，点击切换为常用在前"}
      aria-pressed={sortMode === "frequent"}>{sortMode === "frequent" ? "常用优先" : "配置顺序"}</button>
    <button className="theme-toggle" onClick={toggleTheme}>{theme === "light" ? "夜间" : "日间"}</button>
    <button className="primary" disabled={!hasHosts} title={hasHosts ? "新建转发" : "请先添加 SSH 服务器"} onClick={openTunnel}>
      {advancedMode ? "+ 新建 Tunnel / 代理" : "+ 新建 Tunnel"}</button>
  </div></header>;
}
