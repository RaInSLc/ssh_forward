import { describe, expect, it } from "vitest";
import { presentTunnel } from "./tunnelPresentation";
import type { Host, Tunnel } from "./types";

const host: Host = { id: "host", name: "server", hostname: "2001:db8::1",
  port: 22, username: "user", auth: { type: "ssh_agent" }, enabled: true };
const jumpHost: Host = { id: "jump", name: "跳板机A", hostname: "10.0.0.1",
  port: 22, username: "user", auth: { type: "ssh_agent" }, enabled: true };
const tunnel: Tunnel = { id: "tunnel", name: "web", host_id: host.id, type: "local",
  local: { host: "::1", port: 8080 }, remote: { host: "2001:db8::2", port: 80 },
  enabled: true, auto_open_browser: false };

describe("IPv6 endpoint links", () => {
  it("produces a copyable host:port that matches the local listener", () => {
    const model = presentTunnel(tunnel, [host]);
    expect(model.copyAddress).toBe("[::1]:8080");
    expect(model.sourceAddress).toBe("[::1]:8080");
    expect(model.targetAddress).toBe("[2001:db8::2]:80");
  });

  it("formats SOCKS5 and remote forwarding addresses", () => {
    expect(presentTunnel({ ...tunnel, type: "dynamic" }, [host]).copyAddress)
      .toBe("socks5://[::1]:8080");
    const remote = presentTunnel({ ...tunnel, type: "remote" }, [host]);
    expect(remote.copyAddress).toBe("[2001:db8::2]:80");
    expect(remote.sourceAddress).toBe("[2001:db8::2]:80");
    expect(remote.targetAddress).toBe("[::1]:8080");
  });

  it("keeps specific non-loopback remote bind addresses without the SSH hostname", () => {
    const remote = presentTunnel({
      ...tunnel, type: "remote", remote: { host: "10.0.0.5", port: 9000 },
    }, [host]);
    expect(remote.copyAddress).toBe("10.0.0.5:9000");
    const wildcard = presentTunnel({
      ...tunnel, type: "remote", remote: { host: "0.0.0.0", port: 9000 },
    }, [host]);
    expect(wildcard.copyAddress).toBe("[2001:db8::1]:9000");
  });

  it.each(["127.0.0.1", "localhost"])("preserves %s links", (address) => {
    const model = presentTunnel({ ...tunnel, local: { host: address, port: 8080 } }, [host]);
    expect(model.copyAddress).toBe(`${address}:8080`);
  });

  it("keeps loopback remote copy addresses without the SSH hostname", () => {
    const remote = presentTunnel({
      ...tunnel, type: "remote", remote: { host: "127.0.0.1", port: 9000 },
    }, [host]);
    expect(remote.copyAddress).toBe("127.0.0.1:9000");
    expect(remote.sourceAddress).toBe("127.0.0.1:9000");
  });
});

describe("route chain and scope hint", () => {
  it("shows direct and jump-host routes", () => {
    expect(presentTunnel(tunnel, [host]).routeChain).toBe("本机 -> server");
    const jumped = { ...host, jump_host_id: jumpHost.id };
    expect(presentTunnel({ ...tunnel, host_id: host.id }, [jumped, jumpHost]).routeChain)
      .toBe("本机 -> 跳板机A -> server");
  });

  it("marks remote forwarding as reverse", () => {
    const model = presentTunnel({ ...tunnel, type: "remote" }, [host]);
    expect(model.routeChain).toBe("本机 <- server（反向回传）");
  });

  it("describes loopback, wildcard and remote bind scope", () => {
    expect(presentTunnel(tunnel, [host]).scopeHint).toBe("仅本机可见");
    expect(presentTunnel({ ...tunnel, local: { host: "0.0.0.0", port: 8080 } }, [host]).scopeHint)
      .toBe("非回环监听");
    expect(presentTunnel({ ...tunnel, type: "remote" }, [host]).scopeHint)
      .toBe("受服务端策略决定");
  });

  it("warns about wildcard dynamic listeners without the 全网 wording", () => {
    const model = presentTunnel({
      ...tunnel, type: "dynamic", local: { host: "0.0.0.0", port: 1080 },
    }, [host]);
    expect(model.scopeHint).toBe("非回环监听，请确认访问范围");
    expect(model.targetAddress).toBe("2001:db8::1");
    expect(model.targetAddress).not.toContain("全网");
    expect(presentTunnel({ ...tunnel, type: "dynamic" }, [host]).scopeHint).toBe("仅本机可见");
  });
});
