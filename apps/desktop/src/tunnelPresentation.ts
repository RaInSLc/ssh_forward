import { normalizeListenAddress } from "./listenAddresses";
import type { Host, Status, Tunnel, TunnelGroup, TunnelType } from "./types";

export type TunnelPresentation = {
  tunnel: Tunnel;
  host?: Host;
  status: Status;
  statusLabel: string;
  running: boolean;
  starting: boolean;
  reconnecting: boolean;
  stopping: boolean;
  paused: boolean;
  canStart: boolean;
  canStop: boolean;
  modeShort: string;
  modeLong: string;
  sourceLabel: string;
  sourceAddress: string;
  targetLabel: string;
  targetAddress: string;
  copyAddress: string;
  copyLabel: string;
  routeChain: string;
  scopeHint: string;
};

const statusLabels = {
  stopped: "已停止",
  starting: "启动中",
  running: "运行中",
  stopping: "停止中",
  reconnecting: "重连等待",
  paused: "重连已暂停",
  error: "异常",
} as const;

export const endpointAddress = (host: string, port: number | string) =>
  `${host.includes(":") && !host.startsWith("[") ? `[${host}]` : host}:${port}`;

const bareHost = (host: string) => host.trim().toLowerCase().replace(/^\[|\]$/g, "");

const isLoopbackHost = (host: string) => {
  const value = bareHost(host);
  return value === "localhost" || value === "::1" || value.startsWith("127.");
};

const isWildcardHost = (host: string) => {
  const value = normalizeListenAddress(host);
  return value === "0.0.0.0" || value === "::" || value === "*";
};

// Bind endpoints describe the listener. A wildcard is not an address to dial.
export function accessAddress(kind: TunnelType, listen: string, sshHost?: string): string {
  const split = listen.lastIndexOf(":");
  const host = listen.slice(0, split);
  let address = listen;
  if (split >= 0 && isWildcardHost(host)) {
    // 本机客户端只走同地址族的回环。反向入口在 B，不能替换成本机地址。
    const local = normalizeListenAddress(host) === "::" ? "::1" : "127.0.0.1";
    const target = kind === "remote" ? sshHost : local;
    if (!target || isWildcardHost(target)) return "";
    address = endpointAddress(target, listen.slice(split + 1));
  }
  return kind === "dynamic" ? `socks5://${address}` : address;
}

export function distinctCopyAddress(listen: string, address: string) {
  return !!address && address !== listen && address !== `socks5://${listen}`;
}

function jumpHostNames(host: Host | undefined, hosts: Host[]): string[] {
  const names: string[] = [];
  const seen = new Set<string>();
  let current = host;
  while (current?.jump_host_id && !seen.has(current.id)) {
    seen.add(current.id);
    const jump = hosts.find((item) => item.id === current?.jump_host_id);
    if (!jump) break;
    names.unshift(jump.name);
    current = jump;
  }
  return names;
}

export function presentTunnel(
  tunnel: Tunnel,
  hosts: Host[],
  status: Status = { state: "stopped" },
): TunnelPresentation {
  const host = hosts.find((item) => item.id === tunnel.host_id);
  const running = status.state === "running";
  const starting = status.state === "starting";
  const reconnecting = status.state === "reconnecting";
  const stopping = status.state === "stopping";
  const paused = status.state === "paused";
  const enabled = tunnel.enabled && host?.enabled === true;
  const remote = tunnel.remote ?? { host: "127.0.0.1", port: 0 };
  const targetHostName = host?.name ?? "远端服务器";
  const routeNodes = ["本机", ...jumpHostNames(host, hosts), targetHostName];
  const routeChain = tunnel.type === "remote"
    ? `${routeNodes.join(" <- ")}（反向回传）`
    : routeNodes.join(" -> ");
  const scopeHint = tunnel.type === "remote"
    ? "受服务端策略决定"
    : tunnel.type === "dynamic" && isWildcardHost(tunnel.local.host)
      ? "非回环监听，请确认访问范围"
      : isLoopbackHost(tunnel.local.host)
        ? "仅本机可见"
        : "非回环监听";
  const base = {
    tunnel, host, status, running, starting, stopping, reconnecting, paused,
    statusLabel: statusLabels[status.state],
    canStart: enabled && (status.state === "stopped" || status.state === "error" || paused),
    canStop: running || starting || reconnecting,
    routeChain, scopeHint,
  };
  if (tunnel.type === "dynamic") {
    return {
      ...base, modeShort: "SOCKS5", modeLong: "SOCKS5 动态代理",
      sourceLabel: "代理端口", sourceAddress: endpointAddress(tunnel.local.host, tunnel.local.port),
      targetLabel: "出口", targetAddress: host?.hostname ?? "远端服务器",
      copyAddress: accessAddress(tunnel.type, endpointAddress(tunnel.local.host, tunnel.local.port)),
      copyLabel: "复制代理",
    };
  }
  if (tunnel.type === "remote") {
    return {
      ...base, modeShort: "Remote", modeLong: "Remote 反向转发",
      sourceLabel: "远端绑定", sourceAddress: endpointAddress(remote.host, remote.port),
      targetLabel: "本地目标", targetAddress: endpointAddress(tunnel.local.host, tunnel.local.port),
      copyAddress: accessAddress(tunnel.type, endpointAddress(remote.host, remote.port), host?.hostname),
      copyLabel: "复制远端绑定地址",
    };
  }
  return {
    ...base, modeShort: "Local", modeLong: "Local 本地转发",
    sourceLabel: "本地监听", sourceAddress: endpointAddress(tunnel.local.host, tunnel.local.port),
    targetLabel: "远端目标", targetAddress: endpointAddress(remote.host, remote.port),
    copyAddress: accessAddress(tunnel.type, endpointAddress(tunnel.local.host, tunnel.local.port)),
    copyLabel: "复制地址",
  };
}

export function groupTunnels(hosts: Host[], tunnels: Tunnel[]): TunnelGroup[] {
  const hostIds = new Set(hosts.map((host) => host.id));
  const groups = hosts.map((host) => ({
    key: host.id,
    name: host.name,
    caption: `${host.username}@${host.hostname}:${host.port}`,
    tunnels: tunnels.filter((tunnel) => tunnel.host_id === host.id),
  })).filter((group) => group.tunnels.length > 0);
  const orphans = tunnels.filter((tunnel) => !hostIds.has(tunnel.host_id));
  if (orphans.length) {
    groups.push({
      key: "__orphan__", name: "未关联服务器",
      caption: "配置中引用的服务器已不存在", tunnels: orphans,
    });
  }
  return groups;
}
