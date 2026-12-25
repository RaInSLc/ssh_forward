const normalize = (value: string) => {
  const trimmed = value.trim().toLowerCase();
  return trimmed.startsWith("[") && trimmed.endsWith("]")
    ? trimmed.slice(1, -1)
    : trimmed;
};

const isIpv4 = (host: string) =>
  /^(\d{1,3}\.){3}\d{1,3}$/.test(host) && host.split(".").every((part) => Number(part) <= 255);

const isIpv6 = (host: string) => host.includes(":") && /^[0-9a-f:.]+$/.test(host);

const isLoopback = (host: string) =>
  host === "localhost" || host === "::1" || (isIpv4(host) && host.startsWith("127."));

const isV4 = (host: string) => host === "localhost" || isIpv4(host);

const isV6 = (host: string) => host === "localhost" || isIpv6(host);

export const listenAddressesConflict = (left: string, right: string) => {
  const first = normalize(left);
  const second = normalize(right);
  if (first === second) return true;
  if (isLoopback(first) && isLoopback(second)) return true;
  return first === "0.0.0.0" && isV4(second)
    || second === "0.0.0.0" && isV4(first)
    || first === "::" && isV6(second)
    || second === "::" && isV6(first);
};
