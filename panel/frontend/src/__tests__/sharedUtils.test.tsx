import { describe, it, expect, vi, afterEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import {
  formatBytes,
  formatSize,
  formatDate,
  timeAgo,
  formatUptime,
  safeHttpUrl,
  safeHttpsUrl,
} from "../utils/format";
import { generateStrongPassword } from "../utils/password";
import WpExtensionTable from "../components/WpExtensionTable";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("shared formatters (utils/format.ts)", () => {
  it("formats byte sizes consistently and handles zero/negative/NaN safely", () => {
    expect(formatSize(0)).toBe("0 B");
    expect(formatSize(0, "—")).toBe("—");
    expect(formatBytes(-5)).toBe("0 B");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(2 * 1024 * 1024)).toBe("2.0 MB");
    expect(formatBytes(3 * 1024 * 1024 * 1024)).toBe("3.0 GB");
  });

  it("formats uptime with optional minutes on multi-day durations", () => {
    expect(formatUptime(null, { fallback: "-" })).toBe("-");
    expect(formatUptime(900)).toBe("15m");
    expect(formatUptime(3 * 3600 + 42 * 60)).toBe("3h 42m");
    expect(formatUptime(2 * 86400 + 5 * 3600 + 12 * 60)).toBe("2d 5h");
    expect(formatUptime(2 * 86400 + 5 * 3600 + 12 * 60, { includeMinutesWithDays: true })).toBe("2d 5h 12m");
  });

  it("validates http/https URLs strictly", () => {
    expect(safeHttpUrl("https://example.com/a")).toBe("https://example.com/a");
    expect(safeHttpUrl("http://shop.local")).toBe("http://shop.local");
    expect(safeHttpUrl("javascript:alert(1)")).toBeUndefined();
    expect(safeHttpsUrl("https://github.com/org/repo")).toBe("https://github.com/org/repo");
    expect(safeHttpsUrl("http://github.com/org/repo")).toBeNull();
  });

  it("handles empty and invalid dates cleanly", () => {
    expect(formatDate(null)).toBe("—");
    expect(formatDate("not-a-date")).toBe("—");
    expect(timeAgo(null, "never")).toBe("never");
    expect(timeAgo(new Date().toISOString())).toBe("just now");
  });
});

describe("CSPRNG password generator (utils/password.ts)", () => {
  it("uses crypto.getRandomValues and produces requested length from charset", () => {
    const spy = vi.spyOn(globalThis.crypto, "getRandomValues");
    const pw = generateStrongPassword(24);
    expect(spy).toHaveBeenCalled();
    expect(pw).toHaveLength(24);
    expect(generateStrongPassword(0)).toBe("");
    const custom = generateStrongPassword(12, "abc123");
    expect(custom).toMatch(/^[abc123]{12}$/);
  });
});

describe("shared WpExtensionTable", () => {
  it("renders plugin rows with accessible switches and update/rollback controls", () => {
    const html = renderToString(
      React.createElement(WpExtensionTable, {
        kind: "plugin",
        items: [
          {
            slug: "akismet",
            name: "akismet",
            title: "Akismet Anti-spam",
            version: "5.3",
            latest_version: "5.4",
            status: "active",
            update: "available",
            update_available: true,
            auto_update: "on",
          },
        ],
        allFilteredCount: 1,
        selected: new Set<string>(),
        onToggleSelect: () => {},
        onToggleSelectAll: () => {},
        busy: false,
        filter: "",
        onFilterChange: () => {},
        autoUpdateAll: false,
        onToggleAutoUpdateAll: () => {},
        onInstallClick: () => {},
        onBulkDelete: () => {},
        onToggleActive: () => {},
        onToggleAutoUpdate: () => {},
        onUpdate: () => {},
        onRollback: () => {},
        onDelete: () => {},
      }),
    );
    const plain = html.replace(/<!-- -->/g, "");
    expect(plain).toContain("Akismet Anti-spam 5.3");
    expect(plain).toContain('role="switch"');
    expect(plain).toContain("Update → 5.4");
    expect(plain).toContain("Rollback");
  });
});
