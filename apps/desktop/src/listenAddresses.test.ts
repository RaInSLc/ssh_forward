import { describe, expect, it } from "vitest";
import { listenAddressesConflict } from "./listenAddresses";

describe("listen address conflict detection", () => {
  it("normalizes loopback aliases and bracketed IPv6", () => {
    expect(listenAddressesConflict(" localhost ", "127.0.0.1")).toBe(true);
    expect(listenAddressesConflict("[::1]", "::1")).toBe(true);
  });

  it("recognizes IPv4 and IPv6 wildcard conflicts independently", () => {
    expect(listenAddressesConflict("0.0.0.0", "localhost")).toBe(true);
    expect(listenAddressesConflict("::", "[::1]")).toBe(true);
    expect(listenAddressesConflict("0.0.0.0", "::1")).toBe(false);
    expect(listenAddressesConflict("::", "127.0.0.1")).toBe(false);
  });

  it("matches wildcard listeners against any address in the same family", () => {
    expect(listenAddressesConflict("0.0.0.0", "192.168.1.20")).toBe(true);
    expect(listenAddressesConflict("192.168.1.20", "0.0.0.0")).toBe(true);
    expect(listenAddressesConflict("::", "fe80::1")).toBe(true);
    expect(listenAddressesConflict("[2001:db8::1]", "::")).toBe(true);
    expect(listenAddressesConflict("[::]", "192.168.1.20")).toBe(false);
    expect(listenAddressesConflict("192.168.1.20", "192.168.1.21")).toBe(false);
  });

  it("normalizes compressed and expanded IPv6 forms as equivalent", () => {
    expect(listenAddressesConflict("2001:db8::1", "2001:0db8:0:0:0:0:0:1")).toBe(true);
    expect(listenAddressesConflict("[2001:db8::1]", "2001:0DB8:0000:0000:0000:0000:0000:0001")).toBe(true);
    expect(listenAddressesConflict("2001:db8::1", "2001:db8::2")).toBe(false);
  });

  it("recognizes expanded all-zero IPv6 as the wildcard ::", () => {
    expect(listenAddressesConflict("0:0:0:0:0:0:0:0", "::")).toBe(true);
    expect(listenAddressesConflict("0:0:0:0:0:0:0:0", "[fe80::1]")).toBe(true);
    expect(listenAddressesConflict("[0:0:0:0:0:0:0:0]", "192.168.1.20")).toBe(false);
  });
});
