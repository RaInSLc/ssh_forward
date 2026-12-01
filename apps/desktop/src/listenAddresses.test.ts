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
});
