import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { isDesktopApp, getDesktopSitePath, deriveDbNameFromDomain } from "../utils/desktop";
import { isNavVisible, navGroups } from "../data/navItems";
import { formatDate, timeAgo } from "../utils/format";

// Ensure window is defined for Node-based test runners
if (typeof (globalThis as any).window === "undefined") {
  (globalThis as any).window = globalThis;
}

describe("Desktop Mode Utils", () => {
  const originalTauri = (window as any).__TAURI__;
  const originalEnvMode = import.meta.env.VITE_APP_MODE;

  beforeEach(() => {
    delete (window as any).__TAURI__;
    (import.meta.env as any).VITE_APP_MODE = undefined;
  });

  afterEach(() => {
    if (originalTauri !== undefined) {
      (window as any).__TAURI__ = originalTauri;
    } else {
      delete (window as any).__TAURI__;
    }
    (import.meta.env as any).VITE_APP_MODE = originalEnvMode;
  });

  it("detects desktop environment correctly", () => {
    (window as any).__TAURI__ = {};
    expect(isDesktopApp()).toBe(true);
    delete (window as any).__TAURI__;
    expect(isDesktopApp()).toBe(false);
  });

  it("detects desktop environment via VITE_APP_MODE", () => {
    (import.meta.env as any).VITE_APP_MODE = "desktop";
    expect(isDesktopApp()).toBe(true);
  });

  it("constructs default Windows site path for local sites", () => {
    const path = getDesktopSitePath("mysite.test");
    expect(path).toBe("%USERPROFILE%\\DockPanel\\sites\\mysite.test");
  });

  it("prunes server-only and VPS-only navigation items when in desktop mode", () => {
    (window as any).__TAURI__ = {};
    expect(isDesktopApp()).toBe(true);

    const serverOnlyPaths = [
      "/dns",
      "/security",
      "/monitoring",
      "/servers",
      "/reseller",
      "/reseller/users",
      "/resellers",
      "/apps",
      "/git-deploys",
      "/terminal",
      "/users",
      "/account",
    ];
    for (const group of navGroups) {
      for (const item of group.items) {
        if (serverOnlyPaths.includes(item.to)) {
          expect(isNavVisible(item, "admin")).toBe(false);
        }
      }
    }
  });

  it("preserves standard developer navigation items in desktop mode", () => {
    (window as any).__TAURI__ = {};
    expect(isDesktopApp()).toBe(true);

    const devPaths = ["/", "/sites", "/databases", "/wordpress-toolkit", "/mail"];
    for (const group of navGroups) {
      for (const item of group.items) {
        if (devPaths.includes(item.to)) {
          expect(isNavVisible(item, "admin")).toBe(true);
        }
      }
    }
  });

  it("formats invalid or missing dates safely instead of returning Invalid Date", () => {
    expect(formatDate(undefined)).toBe("—");
    expect(formatDate(null)).toBe("—");
    expect(formatDate("")).toBe("—");
    expect(formatDate("not-a-valid-date")).toBe("—");
    expect(timeAgo(undefined)).toBe("—");
    expect(timeAgo("")).toBe("—");
    expect(timeAgo("invalid-timestamp")).toBe("—");
    expect(formatDate("2026-01-15T10:30:00Z")).not.toBe("Invalid Date");
  });

  it("derives sanitized database names from domains while preserving _wp convention", () => {
    expect(deriveDbNameFromDomain("old_site_wp", "https://new-shop.example.com/")).toBe("new_shop_example_com_wp");
    expect(deriveDbNameFromDomain("analytics", "Staging.App.io:8443")).toBe("staging_app_io");
    expect(deriveDbNameFromDomain("db", "")).toBe("");
  });
});
