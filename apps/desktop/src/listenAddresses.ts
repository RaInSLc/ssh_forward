const canonicalIpv6 = (host: string): string | null => {
  if (!isIpv6(host)) return null;
  const parts = host.split("::");
  if (parts.length > 2) return null;
  const left = parts[0] ? parts[0].split(":") : [];
  const right = parts.length === 2 && parts[1] ? parts[1].split(":") : [];
  if (![...left, ...right].every((group) => /^[0-9a-f]{1,4}$/.test(group))) return null;
  let groups: string[];
  if (parts.length === 2) {
    const missing = 8 - left.length - right.length;
    if (missing < 1) return null;
    groups = [...left, ...Array<string>(missing).fill("0"), ...right];
  } else {
    if (left.length !== 8) return null;
    groups = left;
  }
  const canonical = groups.map((group) => parseInt(group, 16).toString(16));
  return canonical.every((group) => group === "0") ? "::" : canonical.join(":");
};

export const normalizeListenAddress = (value: string) => {
  const trimmed = value.trim().toLowerCase();
  const host = trimmed.startsWith("[") && trimmed.endsWith("]")
    ? trimmed.slice(1, -1)
    : trimmed;
  return canonicalIpv6(host) ?? host;
};

const isIpv4 = (host: string) =>
  /^(\d{1,3}\.){3}\d{1,3}$/.test(host) && host.split(".").every((part) => Number(part) <= 255);

const isIpv6 = (host: string) => host.includes(":") && /^[0-9a-f:.]+$/.test(host);

const isLoopback = (host: string) =>
  host === "localhost" || host === "::1" || host === "0:0:0:0:0:0:0:1"
  || (isIpv4(host) && host.startsWith("127."));

const isV4 = (host: string) => host === "localhost" || isIpv4(host);

const isV6 = (host: string) => host === "localhost" || isIpv6(host);

export const listenAddressesConflict = (left: string, right: string) => {
  const first = normalizeListenAddress(left);
  const second = normalizeListenAddress(right);
  if (first === second) return true;
  if (isLoopback(first) && isLoopback(second)) return true;
  return first === "0.0.0.0" && isV4(second)
    || second === "0.0.0.0" && isV4(first)
    || first === "::" && isV6(second)
    || second === "::" && isV6(first);
};
