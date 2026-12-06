import { describe, expect, it } from "vitest";
import { browserPreviewUrl, parseBrowserAccess } from "./browserAccess";

describe("browser access path parsing", () => {
  it("treats empty input as a plain http root", () => {
    expect(parseBrowserAccess("  ")).toEqual({ scheme: "http", path: "" });
  });

  it("adds a leading slash to a bare security code", () => {
    expect(parseBrowserAccess("0bf9b742cb")).toEqual({ scheme: "http", path: "/0bf9b742cb" });
  });

  it("keeps scheme and path from a full url but drops host and port", () => {
    expect(parseBrowserAccess("https://example.test:8443/panel/x?y=1#z"))
      .toEqual({ scheme: "https", path: "/panel/x?y=1#z" });
  });

  it("rejects unsupported schemes and protocol-relative values", () => {
    expect(parseBrowserAccess("javascript://alert")).toBeNull();
    expect(parseBrowserAccess("//evil.test/x")).toBeNull();
  });

  it("builds a preview against the local listener", () => {
    expect(browserPreviewUrl("127.0.0.1", 12395, "http://127.0.0.1:37938/0bf9b742cb"))
      .toBe("http://127.0.0.1:12395/0bf9b742cb");
    expect(browserPreviewUrl("::1", 12395, "/0bf9b742cb"))
      .toBe("http://[::1]:12395/0bf9b742cb");
    expect(browserPreviewUrl("127.0.0.1", 12395, "/a b")).toBeNull();
  });
});
