const normalize = (value: string) => {
  const trimmed = value.trim().toLowerCase();
  return trimmed.startsWith("[") && trimmed.endsWith("]")
    ? trimmed.slice(1, -1)
    : trimmed;
};

export const listenAddressesConflict = (left: string, right: string) => {
  const first = normalize(left);
  const second = normalize(right);
  if (first === second) return true;

  const loopback = (host: string) => ["localhost", "127.0.0.1", "::1"].includes(host);
  return loopback(first) && loopback(second)
    || first === "0.0.0.0" && ["localhost", "127.0.0.1"].includes(second)
    || second === "0.0.0.0" && ["localhost", "127.0.0.1"].includes(first)
    || first === "::" && ["localhost", "::1"].includes(second)
    || second === "::" && ["localhost", "::1"].includes(first);
};
