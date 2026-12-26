import type { Host, HostForm, Settings, SettingsForm, Theme, Tunnel, TunnelForm, ViewMode } from "./types";

export const tunnelFormFrom = (tunnel: Tunnel, hostName: string, nameOverride?: string): TunnelForm => ({
  name: nameOverride ?? tunnel.name,
  hostName,
  kind: tunnel.type ?? "local",
  localHost: tunnel.local.host,
  localPort: tunnel.local.port,
  reverseLocalPort: tunnel.type === "remote" ? String(tunnel.local.port) : "",
  remoteHost: tunnel.remote?.host ?? "127.0.0.1",
  remotePort: tunnel.remote?.port ?? 8888,
  gatewayPorts: tunnel.gateway_ports ?? false,
  autoStart: tunnel.auto_start ?? false,
  autoReconnect: tunnel.auto_reconnect ?? true,
  autoOpenBrowser: tunnel.auto_open_browser ?? false,
  browserPath: tunnel.browser_path ?? "",
  enabled: tunnel.enabled ?? true,
  customOptionsText: (tunnel.custom_options ?? []).join("\n"),
});

export const buildHostInput = (
  hostForm: HostForm,
  advancedMode: boolean,
  original?: Host,
) => {
  const options = hostForm.customOptionsText
    .split("\n")
    .map((item) => item.trim())
    .filter(Boolean);
  return {
    name: hostForm.name,
    hostname: hostForm.hostname,
    port: Number(hostForm.port),
    username: hostForm.username,
    authType: hostForm.authType,
    password: hostForm.password || null,
    privateKey: hostForm.privateKey || null,
    jumpHostId: advancedMode ? hostForm.jumpHostId || null : original?.jump_host_id ?? null,
    proxyCommand: advancedMode ? hostForm.proxyCommand || null : original?.proxy_command ?? null,
    identitiesOnly: advancedMode ? hostForm.identitiesOnly : original?.identities_only ?? true,
    certificateFile: advancedMode ? hostForm.certificateFile || null : original?.certificate_file ?? null,
    compression: advancedMode
      ? (original?.compression === undefined && !hostForm.compression ? null : hostForm.compression)
      : (original?.compression ?? null),
    customOptions: advancedMode
      ? (options.length ? options : null)
      : original?.custom_options?.length ? original.custom_options : null,
    enabled: hostForm.enabled,
  };
};

export const buildTunnelInput = (tunnelForm: TunnelForm) => {
  const kind = tunnelForm.kind;
  const dynamic = kind === "dynamic";
  const options = tunnelForm.customOptionsText
    .split("\n")
    .map((item) => item.trim())
    .filter(Boolean);
  return {
    name: tunnelForm.name,
    hostName: tunnelForm.hostName,
    kind,
    localHost: tunnelForm.localHost,
    localPort: kind === "remote" ? Number(tunnelForm.reverseLocalPort) : Number(tunnelForm.localPort),
    remoteHost: dynamic ? null : tunnelForm.remoteHost,
    remotePort: dynamic ? null : Number(tunnelForm.remotePort),
    gatewayPorts: tunnelForm.gatewayPorts,
    customOptions: options.length ? options : null,
    autoStart: tunnelForm.autoStart,
    autoReconnect: tunnelForm.autoReconnect,
    autoOpenBrowser: kind !== "local" ? false : tunnelForm.autoOpenBrowser,
    browserPath: kind !== "local" ? null : tunnelForm.browserPath.trim() || null,
    enabled: tunnelForm.enabled,
  };
};

export const repositoryUrl = "https://github.com/RaInSLc/ssh_forward";

export const newHost = (): HostForm => ({
  name: "", hostname: "", port: 22, username: "", authType: "password",
  privateKey: "", password: "", jumpHostId: "", proxyCommand: "",
  identitiesOnly: true, certificateFile: "", compression: false,
  customOptionsText: "", enabled: true,
});

export const newTunnel = (): TunnelForm => ({
  name: "", hostName: "", kind: "local", localHost: "127.0.0.1",
  localPort: 18888, reverseLocalPort: "", remoteHost: "127.0.0.1", remotePort: 8888,
  gatewayPorts: false, autoStart: false, autoReconnect: true,
  autoOpenBrowser: false, browserPath: "", enabled: true, customOptionsText: "",
});

export const newSettings = (): SettingsForm => ({
  hostKeyPolicy: "accept_new", connectTimeoutSeconds: 10,
  serverAliveIntervalSeconds: 15, serverAliveCountMax: 3,
  tcpKeepAlive: true, compression: false,
});

export const settingsFromSnapshot = (settings: Settings): SettingsForm => ({
  hostKeyPolicy: settings.host_key_policy ?? "accept_new",
  connectTimeoutSeconds: settings.connect_timeout_seconds ?? 10,
  serverAliveIntervalSeconds: settings.server_alive_interval_seconds ?? 15,
  serverAliveCountMax: settings.server_alive_count_max ?? 3,
  tcpKeepAlive: settings.tcp_keep_alive ?? true,
  compression: settings.compression ?? false,
});

export const storedTheme = (): Theme =>
  localStorage.getItem("ssh-forward-theme") === "dark" ? "dark" : "light";
export const storedAdvancedMode = () =>
  localStorage.getItem("ssh-forward-advanced-mode") === "true";
export const storedViewMode = (): ViewMode =>
  localStorage.getItem("ssh-forward-view-mode") === "table" ? "table" : "grid";
export const storedGroupByHost = () =>
  localStorage.getItem("ssh-forward-group-by-host") !== "false";

export const hostKeyPolicyLabels = {
  accept_new: "首次连接自动登记，密钥变更则拒绝（推荐）",
  strict: "仅接受已知主机，未知主机直接拒绝",
  insecure: "不校验主机密钥（存在中间人风险）",
} as const;
