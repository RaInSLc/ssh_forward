import type { HostForm, Settings, SettingsForm, Theme, TunnelForm, ViewMode } from "./types";

export const repositoryUrl = "https://github.com/RaInSLc/ssh_forward";

export const newHost = (): HostForm => ({
  name: "", hostname: "", port: 22, username: "", authType: "password",
  privateKey: "", password: "", jumpHostId: "", proxyCommand: "",
  identitiesOnly: true, certificateFile: "", compression: false,
  customOptionsText: "", enabled: true,
});

export const newTunnel = (): TunnelForm => ({
  name: "", hostName: "", kind: "local", localHost: "127.0.0.1",
  localPort: 18888, remoteHost: "127.0.0.1", remotePort: 8888,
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
