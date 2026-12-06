export type BrowserAccess = { scheme: "http" | "https"; path: string };

const loopbackHosts = ["127.0.0.1", "localhost", "::1", "[::1]"];

export const isBrowserLoopbackHost = (host: string) => loopbackHosts.includes(host);

// 与 Rust 侧 ssh_forward_config::parse_browser_access 保持一致的预览逻辑。
export function parseBrowserAccess(raw: string): BrowserAccess | null {
  const value = raw.trim();
  if (!value) return { scheme: "http", path: "" };

  let scheme: "http" | "https" = "http";
  let rest = value;
  const separator = value.indexOf("://");
  if (separator >= 0) {
    const candidate = value.slice(0, separator).trim().toLowerCase();
    if (candidate !== "http" && candidate !== "https") return null;
    scheme = candidate;
    rest = value.slice(separator + 3);
    const start = rest.search(/[/?#]/);
    rest = start >= 0 ? rest.slice(start) : "";
  }

  if (rest.startsWith("//")) return null;
  if (/[\s\\"<>`\u0000-\u001f\u007f]/.test(rest)) return null;
  if (rest && !rest.startsWith("/") && !rest.startsWith("?") && !rest.startsWith("#")) {
    rest = `/${rest}`;
  }
  return { scheme, path: rest };
}

export function browserPreviewUrl(host: string, port: number, raw: string): string | null {
  const access = parseBrowserAccess(raw);
  if (!access) return null;
  const displayHost = host.startsWith("[") ? host : host === "::1" ? "[::1]" : host;
  return `${access.scheme}://${displayHost}:${port}${access.path}`;
}
