import { describe, expect, it } from "vitest";
import { presentTunnel } from "./tunnelPresentation";
import type { Host, Tunnel } from "./types";

const host: Host = { id: "host", name: "server", hostname: "2001:db8::1",
  port: 22, username: "user", auth: { type: "ssh_agent" }, enabled: true };
const tunnel: Tunnel = { id: "tunnel", name: "web", host_id: host.id, type: "local",
  local: { host: "::1", port: 8080 }, remote: { host: "2001:db8::2", port: 80 },
  enabled: true, auto_open_browser: false };

describe("IPv6 endpoint links", () => {
  it("produces a parseable HTTP URL matching the desktop browser URL", () => {
    const model = presentTunnel(tunnel, [host]);
    expect(model.copyAddress).toBe("http://[::1]:8080");
    expect(new URL(model.copyAddress).hostname).toBe("[::1]");
    expect(model.sourceAddress).toBe("[::1]:8080");
    expect(model.targetAddress).toBe("[2001:db8::2]:80");
  });

  it("formats SOCKS5 and remote forwarding addresses", () => {
    expect(presentTunnel({ ...tunnel, type: "dynamic" }, [host]).copyAddress)
      .toBe("socks5://[::1]:8080");
    const remote = presentTunnel({ ...tunnel, type: "remote" }, [host]);
    expect(remote.copyAddress).toBe("[2001:db8::1]:80");
    expect(remote.sourceAddress).toBe("[2001:db8::2]:80");
    expect(remote.targetAddress).toBe("[::1]:8080");
  });

  it.each(["127.0.0.1", "localhost"])("preserves %s links", (address) => {
    const model = presentTunnel({ ...tunnel, local: { host: address, port: 8080 } }, [host]);
    expect(model.copyAddress).toBe(`http://${address}:8080`);
  });
});
