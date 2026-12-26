import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { newHost, newSettings, newTunnel, settingsFromSnapshot, storedAdvancedMode,
  storedGroupByHost, storedTheme, storedViewMode } from "./appDefaults";
import type { AuthType, Host, HostForm, SettingsForm, Snapshot, Theme, Tunnel,
  TunnelForm, ViewMode } from "./types";
import { groupTunnels } from "./tunnelPresentation";
import { filterTunnels, loadPinnedIds, loadTunnelUsage, recordTunnelUsage, saveSortMode,
  sortTunnelGroups, sortTunnels, storedSortMode, togglePinnedId, type SortMode,
  type StatusFilter, type TunnelUsageMap } from "./tunnelUsage";
import { listenAddressesConflict } from "./listenAddresses";
import { useBatchActions } from "./hooks/useBatchActions";
import { Sidebar, WorkspaceHeader } from "./components/AppChrome";
import { BatchToolbar } from "./components/BatchToolbar";
import { FilterBar } from "./components/FilterBar";
import { TunnelList } from "./components/TunnelList";
import { HostFormModal } from "./components/forms/HostFormModal";
import { TunnelFormModal } from "./components/forms/TunnelFormModal";
import { SettingsFormModal } from "./components/forms/SettingsFormModal";
import { KeyLoginWizardModal } from "./components/forms/KeyLoginWizardModal";
import { AboutModal, DiagnosticsModal } from "./components/InfoModals";
import { AlertModal } from "./components/AlertModal";
import { collectAlerts, mergeAlerts, type AlertPayload } from "./tunnelAlerts";

const fetchAvailablePort = (host?: string) =>
  invoke<number>("get_available_port", { host: host || "127.0.0.1" });

const validInteger = (value: number, min: number) =>
  Number.isInteger(value) && value >= min && value <= 65535;

export default function App() {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [notice, setNotice] = useState("正在加载配置...");
  const [hostForm, setHostForm] = useState<HostForm>(newHost);
  const [tunnelForm, setTunnelForm] = useState<TunnelForm>(newTunnel);
  const [settingsForm, setSettingsForm] = useState<SettingsForm>(newSettings);
  const [hostEditing, setHostEditing] = useState<string | null>(null);
  const [tunnelEditing, setTunnelEditing] = useState<string | null>(null);
  const [panel, setPanel] = useState<"host" | "tunnel" | "settings" | null>(null);
  const [keyWizardHost, setKeyWizardHost] = useState<Host | null>(null);
  const [showAdvancedHost, setShowAdvancedHost] = useState(false);
  const [showAdvancedTunnel, setShowAdvancedTunnel] = useState(false);
  const [formError, setFormError] = useState("");
  const [configPath, setConfigPath] = useState("");
  const [configMessage, setConfigMessage] = useState("");
  const [configBusy, setConfigBusy] = useState(false);
  const [aboutOpen, setAboutOpen] = useState(false);
  const [theme, setTheme] = useState<Theme>(storedTheme);
  const [advancedMode, setAdvancedMode] = useState(storedAdvancedMode);
  const [viewMode, setViewMode] = useState<ViewMode>(storedViewMode);
  const [groupByHost, setGroupByHost] = useState(storedGroupByHost);
  const [sortMode, setSortMode] = useState<SortMode>(storedSortMode);
  const [usage, setUsage] = useState<TunnelUsageMap>(loadTunnelUsage);
  const usageRef = useRef<TunnelUsageMap>(usage);
  const [pinnedIds, setPinnedIds] = useState<string[]>(loadPinnedIds);
  const [searchQuery, setSearchQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [collapsedGroups, setCollapsedGroups] = useState<string[]>([]);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [diagnostics, setDiagnostics] = useState<{ tunnel: string; text: string } | null>(null);
  const [loadingDiagnostics, setLoadingDiagnostics] = useState(false);
  const [updateAvailable, setUpdateAvailable] = useState<Update | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<number | null>(null);
  const [updateDownloaded, setUpdateDownloaded] = useState(false);
  const [updateMessage, setUpdateMessage] = useState("");
  const [alerts, setAlerts] = useState<AlertPayload[]>([]);
  const shownAlerts = useRef<Map<string, Set<string>>>(new Map());
  const settingsDirty = useRef(false);
  const snapshotRequestId = useRef(0);
  const snapshotInFlight = useRef<Promise<void> | null>(null);
  const snapshotQueued = useRef(false);
  const consecutiveSkippedSuccess = useRef(0); const consecutiveSkippedError = useRef(0);
  const snapshotNoticeActive = useRef(true);
  const diagnosticsRequestId = useRef(0);
  const portRequestId = useRef(0);
  const configRequestId = useRef(0);
  const actionLock = useRef(false);

  const appVersion = snapshot?.version ?? "—";
  const supportsPasswordAuth = snapshot?.supportsPasswordAuth ?? true;
  const platform = snapshot?.platform ?? "";
  const hosts = snapshot?.config.hosts ?? [];
  const tunnels = snapshot?.config.tunnels ?? [];
  const statuses = snapshot?.statuses ?? {};
  const filteredTunnels = filterTunnels(tunnels, hosts, statuses, searchQuery, statusFilter);
  const sortedTunnels = sortTunnels(filteredTunnels, statuses, usage, sortMode, pinnedIds);
  const hostGroups = sortTunnelGroups(groupTunnels(hosts, filteredTunnels), statuses, usage, sortMode, pinnedIds);
  const displayedGroups = groupByHost ? hostGroups : [{ key: "__flat__", name: "", caption: "", tunnels: sortedTunnels }];
  // 后台静默记录使用频次，避免点击复制/启动/打开浏览器时卡片在鼠标下突然重排跳动。
  const markTunnelsUsed = (ids: string[]) => {
    usageRef.current = recordTunnelUsage(usageRef.current, ids);
  };
  const togglePinned = (id: string) => setPinnedIds((current) => togglePinnedId(current, id));

  const loadData = () => {
    if (snapshotInFlight.current) {
      snapshotQueued.current = true;
      return snapshotInFlight.current;
    }
    const requestId = ++snapshotRequestId.current;
    const request = (async () => {
      try {
        const res = await invoke<Snapshot>("get_snapshot");
        if (requestId !== snapshotRequestId.current) return;
        if (snapshotQueued.current && consecutiveSkippedSuccess.current === 0) {
          consecutiveSkippedSuccess.current += 1;
          return;
        }
        consecutiveSkippedSuccess.current = 0;
        setSnapshot(res);
        const fresh = collectAlerts(res.statuses ?? {}, shownAlerts.current);
        setAlerts((current) => mergeAlerts(current, fresh, res.statuses ?? {}));
        if (snapshotNoticeActive.current) { setNotice("配置已同步"); snapshotNoticeActive.current = false; }
        if (res.config?.settings && !settingsDirty.current) setSettingsForm(settingsFromSnapshot(res.config.settings));
      } catch (error) {
        if (requestId === snapshotRequestId.current) {
          if (snapshotQueued.current && consecutiveSkippedError.current === 0) {
            consecutiveSkippedError.current += 1;
          } else { consecutiveSkippedError.current = 0;
            snapshotNoticeActive.current = true; setNotice(String(error)); }
        }
      } finally {
        snapshotInFlight.current = null;
        if (snapshotQueued.current) {
          snapshotQueued.current = false;
          void loadData();
        }
      }
    })();
    snapshotInFlight.current = request;
    return request;
  };
  const batch = useBatchActions(loadData, actionLock, markTunnelsUsed);
  const runBatch = (command: "start_tunnel" | "stop_tunnel", items: Tunnel[]) =>
    batch.run(command, items, snapshot?.stopEpoch);
  const tunnelIds = tunnels.map((tunnel) => tunnel.id).join("\n");

  useEffect(() => {
    void loadData();
    const timer = window.setInterval(() => {
      if (document.visibilityState !== "hidden") void loadData();
    }, 1500);
    const visible = () => { if (document.visibilityState === "visible") void loadData(); };
    document.addEventListener("visibilitychange", visible);
    const silentUpdate = window.setTimeout(() => {
      void Promise.resolve(check()).then((update) => {
        if (update?.available) {
          setUpdateAvailable(update);
          setUpdateMessage(`发现新版本 v${update.version}`);
        }
      }).catch(() => { /* 静默检查失败不打扰用户 */ });
    }, 5000);
    return () => {
      window.clearInterval(timer);
      window.clearTimeout(silentUpdate);
      document.removeEventListener("visibilitychange", visible);
    };
  }, []);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem("ssh-forward-theme", theme);
  }, [theme]);
  useEffect(() => {
    const validIds = new Set(tunnels.map((tunnel) => tunnel.id));
    batch.setSelectedIds((selectedIds) => {
      const filtered = selectedIds.filter((id) => validIds.has(id));
      return filtered.length === selectedIds.length ? selectedIds : filtered;
    });
  }, [tunnelIds]);

  const action = async (command: string, payload: Record<string, unknown>) => {
    const bypassActionLock = command === "stop_tunnel";
    if (batch.lock.current || (actionLock.current && !bypassActionLock)) {
      const message = batch.lock.current ? "批量任务进行中，请等待完成或取消剩余任务后再操作" : "其他操作进行中，请稍后再试";
      snapshotNoticeActive.current = false; setNotice(message);
      return message;
    }
    if (!bypassActionLock) actionLock.current = true;
    try {
      await invoke(command, command === "start_tunnel" ? { ...payload, ...(snapshot?.stopEpoch !== undefined
        ? { expectedStopEpoch: snapshot.stopEpoch } : {}), expectedGeneration: snapshot?.configGeneration } : payload);
      if ((command === "start_tunnel" || command === "open_tunnel_in_browser") && typeof payload.name === "string") {
        const used = tunnels.find((item) => item.name === payload.name);
        if (used) markTunnelsUsed([used.id]);
      }
      snapshotNoticeActive.current = false; setNotice("操作完成"); void loadData(); return "";
    }
    catch (error) { const message = String(error); snapshotNoticeActive.current = false; setNotice(message); return message; }
    finally { if (!bypassActionLock) actionLock.current = false; }
  };

  const closePanel = () => { portRequestId.current += 1; configRequestId.current += 1;
    setConfigBusy(false); setFormError(""); setPanel(null); };
  const defaultAuthType = (): AuthType => supportsPasswordAuth ? "password" : "ssh_agent";
  const updateSettings = (patch: Partial<SettingsForm>) => {
    settingsDirty.current = true;
    setSettingsForm((current) => ({ ...current, ...patch }));
  };

  const openHost = (host?: Host) => {
    setFormError(""); setHostEditing(host?.name ?? null);
    setShowAdvancedHost(Boolean(host?.jump_host_id || host?.proxy_command || host?.certificate_file || host?.compression || host?.custom_options?.length));
    setHostForm(host ? {
      name: host.name, hostname: host.hostname, port: host.port, username: host.username,
      authType: host.auth.type, privateKey: host.auth.private_key ?? "", password: "",
      jumpHostId: host.jump_host_id ?? "", proxyCommand: host.proxy_command ?? "",
      identitiesOnly: host.identities_only ?? true, certificateFile: host.certificate_file ?? "",
      compression: host.compression ?? false, customOptionsText: (host.custom_options ?? []).join("\n"),
      enabled: host.enabled,
    } : { ...newHost(), authType: defaultAuthType() });
    setPanel("host");
  };

  const openTunnel = async (tunnel?: Tunnel) => {
    const requestId = ++portRequestId.current;
    setFormError(""); setTunnelEditing(tunnel?.name ?? null);
    setShowAdvancedTunnel(Boolean(tunnel?.gateway_ports || tunnel?.custom_options?.length));
    if (tunnel) {
      const host = hosts.find((item) => item.id === tunnel.host_id);
      setTunnelForm({ name: tunnel.name, hostName: host?.name ?? "", kind: tunnel.type ?? "local",
        localHost: tunnel.local.host, localPort: tunnel.local.port,
        remoteHost: tunnel.remote?.host ?? "127.0.0.1", remotePort: tunnel.remote?.port ?? 8888,
        gatewayPorts: tunnel.gateway_ports ?? false, autoOpenBrowser: tunnel.auto_open_browser ?? false,
        browserPath: tunnel.browser_path ?? "",
        autoStart: tunnel.auto_start ?? false, autoReconnect: tunnel.auto_reconnect ?? true,
        enabled: tunnel.enabled ?? true,
        customOptionsText: (tunnel.custom_options ?? []).join("\n") });
    } else {
      const form = newTunnel(); setTunnelForm(form); setPanel("tunnel");
      try { const port = await fetchAvailablePort(form.localHost);
        if (requestId === portRequestId.current && validInteger(port, 1)) {
          setTunnelForm((current) => ({ ...current, localPort: port }));
        } }
      catch (error) { if (requestId === portRequestId.current) setFormError(`无法分配空闲端口：${String(error)}`); }
      return;
    }
    setPanel("tunnel");
  };

  const duplicateTunnel = (tunnel: Tunnel) => {
    const taken = new Set(tunnels.map((item) => item.name));
    let name = `${tunnel.name}-副本`;
    for (let index = 2; taken.has(name); index += 1) name = `${tunnel.name}-副本${index}`;
    const host = hosts.find((item) => item.id === tunnel.host_id);
    setTunnelEditing(null); setShowAdvancedTunnel(Boolean(tunnel.gateway_ports || tunnel.custom_options?.length));
    setTunnelForm({ name, hostName: host?.name ?? "", kind: tunnel.type, localHost: tunnel.local.host,
      localPort: tunnel.local.port, remoteHost: tunnel.remote?.host ?? "127.0.0.1",
      remotePort: tunnel.remote?.port ?? 8888, gatewayPorts: tunnel.gateway_ports ?? false,
      autoStart: tunnel.auto_start ?? false, autoReconnect: tunnel.auto_reconnect ?? true,
      autoOpenBrowser: tunnel.auto_open_browser ?? false, browserPath: tunnel.browser_path ?? "",
      enabled: tunnel.enabled ?? true,
      customOptionsText: (tunnel.custom_options ?? []).join("\n") });
    setPanel("tunnel");
  };

  const saveHost = async (event: FormEvent) => {
    event.preventDefault(); setFormError("");
    if (!validInteger(Number(hostForm.port), 1)) {
      setFormError("无法保存服务器：SSH 端口必须是 1 到 65535 的整数。"); return;
    }
    const original = hostEditing ? hosts.find((item) => item.name === hostEditing) : undefined;
    const options = hostForm.customOptionsText.split("\n").map((item) => item.trim()).filter(Boolean);
    const input = { name: hostForm.name, hostname: hostForm.hostname, port: Number(hostForm.port),
      username: hostForm.username, authType: hostForm.authType, password: hostForm.password || null,
      privateKey: hostForm.privateKey || null,
      jumpHostId: advancedMode ? hostForm.jumpHostId || null : original?.jump_host_id ?? null,
      proxyCommand: advancedMode ? hostForm.proxyCommand || null : original?.proxy_command ?? null,
      identitiesOnly: advancedMode ? hostForm.identitiesOnly : original?.identities_only ?? true,
      certificateFile: advancedMode ? hostForm.certificateFile || null : original?.certificate_file ?? null,
      compression: advancedMode ? hostForm.compression : original?.compression ?? false,
      customOptions: advancedMode ? options.length ? options : null : original?.custom_options?.length ? original.custom_options : null,
      enabled: hostForm.enabled };
    const error = await action(hostEditing ? "edit_host" : "create_host",
      hostEditing ? { originalName: hostEditing, input } : { input });
    if (error) setFormError(`无法保存服务器：${error}`);
    else { setPanel(null); setHostEditing(null); setHostForm({ ...newHost(), authType: defaultAuthType() }); }
  };

  const saveTunnel = async (event: FormEvent) => {
    event.preventDefault(); setFormError("");
    const kind = tunnelForm.kind;
    const dynamic = kind === "dynamic";
    if (!validInteger(Number(tunnelForm.localPort), 1)
      || (!dynamic && !validInteger(Number(tunnelForm.remotePort), 1))) {
      setFormError("无法保存 Tunnel：端口必须是 1 到 65535 的整数。"); return;
    }
    if (conflict) {
      setFormError(`无法保存 Tunnel：本地端口已被转发“${conflict.name}”占用。`); return;
    }
    const options = tunnelForm.customOptionsText.split("\n").map((item) => item.trim()).filter(Boolean);
    const input = { name: tunnelForm.name, hostName: tunnelForm.hostName, kind,
      localHost: tunnelForm.localHost, localPort: Number(tunnelForm.localPort),
      remoteHost: dynamic ? null : tunnelForm.remoteHost, remotePort: dynamic ? null : Number(tunnelForm.remotePort),
      gatewayPorts: tunnelForm.gatewayPorts,
      customOptions: options.length ? options : null,
      autoStart: tunnelForm.autoStart, autoReconnect: tunnelForm.autoReconnect,
      autoOpenBrowser: kind !== "local" ? false : tunnelForm.autoOpenBrowser,
      browserPath: kind !== "local" ? null : tunnelForm.browserPath.trim() || null,
      enabled: tunnelForm.enabled };
    const error = await action(tunnelEditing ? "edit_tunnel" : "create_tunnel",
      tunnelEditing ? { originalName: tunnelEditing, input } : { input });
    if (error) setFormError(`无法保存 Tunnel：${error}`);
    else { setPanel(null); setTunnelEditing(null); setTunnelForm(newTunnel()); }
  };

  const removeHost = async (name: string) => {
    const host = hosts.find((item) => item.name === name);
    const count = tunnels.filter((item) => item.host_id === host?.id).length;
    if (count) { setFormError(`无法删除服务器：仍有 ${count} 个 Tunnel 关联到此服务器，请先删除对应的 Tunnel。`); return; }
    if (!window.confirm(`确定要删除服务器“${name}”吗？`)) return;
    const error = await action("delete_host", { name });
    if (error) setFormError(`无法删除服务器：${error}`); else { setPanel(null); setHostEditing(null); setHostForm(newHost()); }
  };
  const removeTunnel = async (name: string) => {
    if (!window.confirm(`确定要删除 Tunnel“${name}”吗？`)) return;
    const error = await action("delete_tunnel", { name });
    if (error) setFormError(`无法删除 Tunnel：${error}`); else { setPanel(null); setTunnelEditing(null); setTunnelForm(newTunnel()); }
  };

  const saveSettings = async (event: FormEvent) => {
    event.preventDefault(); setFormError("");
    if (!validInteger(Number(settingsForm.connectTimeoutSeconds), 1)
      || !validInteger(Number(settingsForm.serverAliveIntervalSeconds), 0)
      || !validInteger(Number(settingsForm.serverAliveCountMax), 0)) {
      setFormError("保存设置失败：连接与保活参数必须是有效整数，连接超时至少为 1 秒。"); return;
    }
    if (settingsForm.hostKeyPolicy === "insecure" && !window.confirm("关闭主机密钥校验后存在中间人攻击风险。确定继续吗？")) return;
    const input = { hostKeyPolicy: settingsForm.hostKeyPolicy,
      connectTimeoutSeconds: Number(settingsForm.connectTimeoutSeconds),
      serverAliveIntervalSeconds: Number(settingsForm.serverAliveIntervalSeconds),
      serverAliveCountMax: Number(settingsForm.serverAliveCountMax), tcpKeepAlive: settingsForm.tcpKeepAlive,
      compression: settingsForm.compression };
    const error = await action("save_settings", { input });
    if (error) setFormError(`保存设置失败：${error}`);
    else { settingsDirty.current = false; setPanel(null); }
  };

  const validateConfigPath = async () => {
    const requestId = ++configRequestId.current; const path = configPath; setConfigBusy(true);
    try { const message = await invoke<string>("validate_config", { path });
      if (requestId === configRequestId.current && path === configPath) setConfigMessage(message); }
    catch (error) { if (requestId === configRequestId.current) setConfigMessage(`配置校验失败：${String(error)}`); }
    finally { if (requestId === configRequestId.current) setConfigBusy(false); }
  };
  const switchConfigPath = async () => {
    const requestId = ++configRequestId.current; ++snapshotRequestId.current; setConfigBusy(true);
    try {
      const next = await invoke<Snapshot>("set_config_path", { path: configPath });
      if (requestId !== configRequestId.current) return;
      snapshotQueued.current = false; setSnapshot(next); setConfigPath(next.path);
      setUsage(usageRef.current);
      shownAlerts.current.clear(); setAlerts([]);
      setSettingsForm(settingsFromSnapshot(next.config.settings)); settingsDirty.current = false;
      batch.reset(); setFormError(""); setConfigMessage("配置已切换并设为下次启动默认路径");
      setNotice("配置已同步");
    } catch (error) { if (requestId === configRequestId.current) setConfigMessage(`切换配置失败：${String(error)}`); }
    finally { if (requestId === configRequestId.current) setConfigBusy(false); }
  };

  const showDiagnostics = async (name: string) => {
    const requestId = ++diagnosticsRequestId.current;
    setLoadingDiagnostics(true); setDiagnostics({ tunnel: name, text: "" });
    try {
      const text = await invoke<string>("get_tunnel_diagnostics", { name });
      if (requestId === diagnosticsRequestId.current) setDiagnostics({ tunnel: name, text });
    } catch (error) {
      if (requestId === diagnosticsRequestId.current) setDiagnostics({ tunnel: name, text: String(error) });
    } finally {
      if (requestId === diagnosticsRequestId.current) setLoadingDiagnostics(false);
    }
  };
  const checkTunnelHealth = async (tunnel: Tunnel) => {
    const requestId = ++diagnosticsRequestId.current;
    setLoadingDiagnostics(true); setDiagnostics({ tunnel: tunnel.name, text: "" });
    try {
      const result = await invoke<string>("check_tunnel_health", {
        name: tunnel.name, probeHttp: false,
      });
      if (requestId === diagnosticsRequestId.current) {
        setDiagnostics({ tunnel: tunnel.name, text: typeof result === "string" ? result : JSON.stringify(result, null, 2) });
      }
    } catch (error) {
      if (requestId === diagnosticsRequestId.current) setDiagnostics({ tunnel: tunnel.name, text: String(error) });
    } finally {
      if (requestId === diagnosticsRequestId.current) setLoadingDiagnostics(false);
    }
  };
  const closeDiagnostics = () => { diagnosticsRequestId.current += 1; setLoadingDiagnostics(false); setDiagnostics(null); };
  const copy = async (text: string, id: string) => {
    try {
      await navigator.clipboard.writeText(text); setCopiedId(id); setTimeout(() => setCopiedId(null), 2000);
      const match = /^(?:card|tbl)-(?:local|remote|dynamic)-(.+)$/.exec(id);
      if (match) markTunnelsUsed([match[1]]);
    }
    catch (error) { snapshotNoticeActive.current = false; setNotice(`复制失败：${String(error)}`); }
  };

  const checkForUpdates = async () => {
    try { setCheckingUpdate(true); setUpdateMessage("正在检查更新..."); const update = await check();
      if (update?.available) { setUpdateAvailable(update); setUpdateMessage(`发现新版本 v${update.version}`); }
      else { setUpdateAvailable(null); setUpdateMessage(`当前已是最新版本 (v${appVersion})`); }
    } catch (error) { setUpdateMessage(`检查更新提示: ${String(error)}`); }
    finally { setCheckingUpdate(false); }
  };
  const installUpdate = async () => {
    if (!updateAvailable) return;
    try { setUpdateProgress(0); let downloaded = 0; let length = 0;
      await updateAvailable.downloadAndInstall((event) => {
        if (event.event === "Started") length = event.data.contentLength ?? 0;
        if (event.event === "Progress") { downloaded += event.data.chunkLength; if (length) setUpdateProgress(Math.round(downloaded / length * 100)); }
        if (event.event === "Finished") setUpdateProgress(100);
      }); setUpdateDownloaded(true); setUpdateMessage("更新已安装完成，点击下方按钮立即重启生效。");
    } catch (error) { setUpdateMessage(`更新失败: ${String(error)}`); setUpdateProgress(null); }
  };
  const restartApp = async () => {
    try { setUpdateMessage("正在重启应用..."); await invoke("restart_app"); }
    catch (error) { setUpdateMessage(`重启失败: ${String(error)}`); }
  };
  const openHostTerminal = async (host: Host) => {
    try { const message = await invoke<string>("open_host_terminal", { name: host.name });
      snapshotNoticeActive.current = false; setNotice(message); }
    catch (error) { snapshotNoticeActive.current = false; setNotice(String(error)); }
  };

  const conflict = tunnelForm.kind === "remote" ? undefined : tunnels.find((item) =>
    item.enabled && item.type !== "remote" && item.name !== tunnelEditing
    && listenAddressesConflict(item.local.host, tunnelForm.localHost)
    && item.local.port === Number(tunnelForm.localPort));
  const toggleSelected = (id: string) => batch.setSelectedIds(batch.selectedIds.includes(id)
    ? batch.selectedIds.filter((item) => item !== id) : [...batch.selectedIds, id]);

  return <main><Sidebar hosts={hosts} advancedMode={advancedMode} notice={notice} supervisor={snapshot?.supervisor}
    scheduler={snapshot?.scheduler} path={snapshot?.path}
    version={appVersion} hasUpdate={Boolean(updateAvailable)} openHost={openHost} openHostTerminal={openHostTerminal}
    openSettings={() => { settingsDirty.current = false;
      if (snapshot) { setSettingsForm(settingsFromSnapshot(snapshot.config.settings)); setConfigPath(snapshot.path); }
      setConfigMessage(""); setPanel("settings"); }}
    openAbout={() => setAboutOpen(true)} />
    <section className="workspace"><WorkspaceHeader advancedMode={advancedMode} viewMode={viewMode} groupByHost={groupByHost}
      sortMode={sortMode} theme={theme} hasHosts={!!hosts.length} toggleAdvanced={() => { const next = !advancedMode; setAdvancedMode(next); localStorage.setItem("ssh-forward-advanced-mode", String(next)); }}
      toggleView={() => { const next = viewMode === "grid" ? "table" : "grid"; setViewMode(next); localStorage.setItem("ssh-forward-view-mode", next); }}
      toggleGroup={() => { const next = !groupByHost; setGroupByHost(next); localStorage.setItem("ssh-forward-group-by-host", String(next)); }}
      toggleSort={() => {
        const next: SortMode = sortMode === "frequent" ? "config" : "frequent";
        if (next === "frequent") setUsage(usageRef.current);
        setSortMode(next); saveSortMode(next);
      }}
      toggleTheme={() => setTheme(theme === "light" ? "dark" : "light")} openTunnel={() => void openTunnel()} />
      <p className="operation-notice" role="log" aria-live="polite">{notice}</p>
      <FilterBar tunnels={tunnels} statuses={statuses} query={searchQuery} setQuery={setSearchQuery}
        statusFilter={statusFilter} setStatusFilter={setStatusFilter} />
      <BatchToolbar tunnels={sortedTunnels} groups={hostGroups} selectedIds={batch.selectedIds} setSelectedIds={batch.setSelectedIds}
        busy={batch.busy} cancelRequested={batch.cancelRequested} progress={batch.progress} retry={batch.retry}
        result={batch.result} run={runBatch} requestCancel={batch.requestCancel} />
      <TunnelList hosts={hosts} tunnels={tunnels} statuses={statuses} groups={displayedGroups} groupByHost={groupByHost}
        collapsedGroups={collapsedGroups} viewMode={viewMode} advancedMode={advancedMode} selectedIds={batch.selectedIds}
        pinnedIds={pinnedIds} batchBusy={batch.busy} copiedId={copiedId}
        hasActiveFilter={Boolean(searchQuery.trim() || statusFilter !== "all")}
        toggleGroup={(key) => setCollapsedGroups((items) => items.includes(key) ? items.filter((item) => item !== key) : [...items, key])}
        toggleSelected={toggleSelected} togglePinned={togglePinned} setSelectedIds={batch.setSelectedIds}
        runGroup={runBatch} copy={copy} action={action} edit={(tunnel) => void openTunnel(tunnel)} duplicate={duplicateTunnel}
        remove={removeTunnel} diagnostics={showDiagnostics} checkHealth={checkTunnelHealth} editHost={openHost} />
    </section>
    {panel === "host" && <HostFormModal editing={hostEditing} form={hostForm} setForm={setHostForm} hosts={hosts}
      advancedMode={advancedMode} showAdvanced={showAdvancedHost} setShowAdvanced={setShowAdvancedHost}
      supportsPasswordAuth={supportsPasswordAuth} platform={platform} error={formError} close={closePanel} save={saveHost} remove={removeHost}
      configureKey={hostEditing && platform === "windows" ? () => { const host = hosts.find((item) => item.name === hostEditing);
        if (host) { setPanel(null); setKeyWizardHost(host); } } : undefined} />}
    {panel === "tunnel" && <TunnelFormModal editing={tunnelEditing} form={tunnelForm} setForm={setTunnelForm} hosts={hosts}
      advancedMode={advancedMode || tunnelForm.kind !== "local" || tunnelForm.gatewayPorts || !!tunnelForm.customOptionsText}
      showAdvanced={showAdvancedTunnel} setShowAdvanced={setShowAdvancedTunnel} conflict={conflict}
      error={formError} close={closePanel} save={saveTunnel} remove={removeTunnel}
      randomPort={async () => {
        const requestId = ++portRequestId.current; const host = tunnelForm.localHost;
        try { const port = await fetchAvailablePort(host);
          if (requestId === portRequestId.current && validInteger(port, 1)) { setTunnelForm((form) =>
            form.localHost === host ? { ...form, localPort: port } : form); setFormError(""); } }
        catch (error) { if (requestId === portRequestId.current) setFormError(`无法分配空闲端口：${String(error)}`); }
      }} />}
    {panel === "settings" && <SettingsFormModal form={settingsForm} update={updateSettings}
      configPath={configPath} setConfigPath={(path) => { ++configRequestId.current; setConfigPath(path); setConfigMessage(""); }}
      configMessage={configMessage} configBusy={configBusy}
      knownHostsPath={snapshot?.knownHostsPath} validateConfig={validateConfigPath} switchConfig={switchConfigPath}
      onHostsImported={loadData} error={formError} close={closePanel} save={saveSettings} />}
    {diagnostics && <DiagnosticsModal diagnostics={diagnostics} loading={loadingDiagnostics}
      copied={copiedId === `diag-${diagnostics.tunnel}`} close={closeDiagnostics}
      copy={() => void copy(diagnostics.text, `diag-${diagnostics.tunnel}`)} />}
    {aboutOpen && <AboutModal version={appVersion} update={updateAvailable} checking={checkingUpdate} progress={updateProgress}
      downloaded={updateDownloaded} message={updateMessage} close={() => setAboutOpen(false)}
      checkUpdate={checkForUpdates} install={installUpdate} restart={restartApp} />}
    {alerts.length > 0 && <AlertModal alerts={alerts} statuses={statuses}
      close={() => setAlerts([])}
      diagnostics={(tunnel) => { setAlerts([]); void showDiagnostics(tunnel); }} />}
    {keyWizardHost && <KeyLoginWizardModal host={keyWizardHost} close={() => setKeyWizardHost(null)}
      completed={async () => { await loadData(); setNotice("密钥登录配置完成"); }} />}
  </main>;
}
