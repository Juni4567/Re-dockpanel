import { describe, it, expect, afterEach } from "vitest";
import { withDesktopToken, getDesktopAuthHeaders } from "../api";

if (typeof (globalThis as unknown as { window?: unknown }).window === "undefined") {
  (globalThis as unknown as { window: unknown }).window = globalThis;
}

describe("Desktop Auth Token Helpers", () => {
  const win = window as unknown as { __DOCKPANEL_TOKEN__?: string };

  afterEach(() => {
    delete win.__DOCKPANEL_TOKEN__;
  });

  it("appends ?token= or &token= to EventSource URLs when __DOCKPANEL_TOKEN__ is set", () => {
    expect(withDesktopToken("/api/sites/1/provision-log")).toBe("/api/sites/1/provision-log");

    win.__DOCKPANEL_TOKEN__ = "secret-abc";
    expect(withDesktopToken("/api/sites/1/provision-log")).toBe(
      "/api/sites/1/provision-log?token=secret-abc",
    );
    expect(withDesktopToken("/api/sites/1/logs/stream?type=access&lines=200")).toBe(
      "/api/sites/1/logs/stream?type=access&lines=200&token=secret-abc",
    );
    expect(getDesktopAuthHeaders()).toEqual({ Authorization: "Bearer secret-abc" });
  });
});
