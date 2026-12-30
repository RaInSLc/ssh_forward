export type AuthType = "ssh_agent" | "private_key" | "password";
export type TunnelType = "local" | "dynamic" | "remote";
export type Theme = "light" | "dark";
export type ViewMode = "grid" | "table";
export type HostKeyPolicy = "accept_new" | "strict" | "insecure";
export type TunnelState = "stopped" | "starting" | "running" | "stopping" | "reconnecting" | "paused" | "error";

export type Host = {
  id: string;
  name: string;
  hostname: string;
  port: number;
  username: string;
  auth: {
    type: AuthType;
    private_key?: string;
    credential_id?: string;
    encrypted_password?: string;
  };
  jump_host_id?: string;
  proxy_command?: string;
  identities_only?: boolean;
  certificate_file?: string;
  compression?: boolean;
  custom_options?: string[];
  enabled: boolean;
};

export type Endpoint = { host: string; port: number };

export type Tunnel = {
  id: string;
  name: string;
  host_id: string;
  type: TunnelType;
  local: Endpoint;
  remote?: Endpoint;
  gateway_ports?: boolean;
  custom_options?: string[];
  auto_start?: boolean;
  auto_reconnect?: boolean;
  auto_open_browser: boolean;
  browser_path?: string;
  enabled: boolean;
};

export type Settings = {
  host_key_policy: HostKeyPolicy;
  connect_timeout_seconds: number;
  server_alive_interval_seconds: number;
  server_alive_count_max: number;
  tcp_keep_alive: boolean;
  compression: boolean;
};

export type AlertKind =
  | "forwardingDenied" | "remoteBindFailed" | "localBindFailed" | "channelOpenFailed"
  | "remoteServiceDown" | "sshUnreachable" | "networkError" | "configuration";

export type Status = {
  state: TunnelState;
  message?: string;
  alertKind?: AlertKind;
  startedAtMs?: number;
  reconnectCount?: number;
  configDrift?: string;
};

export type AppPreferences = {
  closeToTray: boolean;
  autoLaunch: boolean;
};

export type SshConfigHostCandidate = {
  name: string;
  hostname: string;
  port: number;
  username: string;
  privateKey?: string;
};

export type ActiveInstance = {
  instanceId: number;
  tunnelId: string;
  tunnelKind?: TunnelType;
  gatewayPorts?: boolean;
  targetHostname?: string;
  jumpHostname?: string;
  name: string;
  localListen: string;
  targetSummary: string;
  listenEndpoint?: string;
  targetEndpoint?: string;
  state: string;
  removedFromConfig: boolean;
  configDrift?: string;
};

export type Snapshot = {
  path: string;
  version?: string;
  platform?: string;
  supportsPasswordAuth?: boolean;
  knownHostsPath?: string;
  stopEpoch?: number;
  configGeneration?: number;
  configEpoch?: number;
  supervisor: { state: "running" | "stopped" | "failed"; message?: string };
  scheduler?: { active: number; pending: number; limit: number };
  config: { settings: Settings; hosts: Host[]; tunnels: Tunnel[] };
  statuses: Record<string, Status>;
  statusesById?: Record<string, Status>;
  activeInstances?: ActiveInstance[];
};

export type TunnelGroup = {
  key: string;
  name: string;
  caption: string;
  tunnels: Tunnel[];
};

export type HostForm = {
  name: string;
  hostname: string;
  port: number;
  username: string;
  authType: AuthType;
  privateKey: string;
  password: string;
  jumpHostId: string;
  proxyCommand: string;
  identitiesOnly: boolean;
  certificateFile: string;
  compression: boolean;
  customOptionsText: string;
  enabled: boolean;
};

export type TunnelForm = {
  name: string;
  hostName: string;
  kind: TunnelType;
  localHost: string;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  reverseLocalHost: string;
  reverseLocalPort: string;
  reverseRemoteHost: string;
  reverseRemotePort: number;
  dynamicListenHost: string;
  dynamicListenPort: number;
  gatewayPorts: boolean;
  autoStart: boolean;
  autoReconnect: boolean;
  autoOpenBrowser: boolean;
  browserPath: string;
  enabled: boolean;
  customOptionsText: string;
};

export type SettingsForm = {
  hostKeyPolicy: HostKeyPolicy;
  connectTimeoutSeconds: number;
  serverAliveIntervalSeconds: number;
  serverAliveCountMax: number;
  tcpKeepAlive: boolean;
  compression: boolean;
};

export type Action = (
  command: string,
  payload: Record<string, unknown>,
) => Promise<string>;

export type KeyInfo = {
  privateKeyPath: string;
  keyType: string;
  fingerprint: string;
};

export type KeyToolStatus = { sshVersion: string; keygenAvailable: boolean };
export type KeyDeployResult = { disposition: "inserted" | "already_present"; fingerprint: string };
