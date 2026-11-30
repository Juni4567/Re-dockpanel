import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import DatabaseImportPanel from "../components/DatabaseImportPanel";

describe("DatabaseImportPanel", () => {
  const originalTauri = typeof window !== "undefined" ? (window as any).__TAURI__ : undefined;

  beforeEach(() => {
    if (typeof (globalThis as any).window === "undefined") {
      (globalThis as any).window = globalThis;
    }
    (window as any).__TAURI__ = {};
  });

  afterEach(() => {
    if (originalTauri !== undefined) {
      (window as any).__TAURI__ = originalTauri;
    } else {
      delete (window as any).__TAURI__;
    }
  });

  it("renders upload control, directory DB selector, source URL rewrite field, and import action for WordPress site", () => {
    const html = renderToString(
      React.createElement(DatabaseImportPanel, {
        siteId: "site-1",
        domain: "shop.local",
        isWordPress: true,
        targetUrl: "https://shop.local",
        initialDetectedDbs: [
          {
            name: "dump.sql.gz",
            path: "E:\\sites\\shop\\dump.sql.gz",
            relative_path: "dump.sql.gz",
            size_bytes: 1024 * 1024,
            detected_site_url: "https://old-shop.com",
            detected_prefix: "wp_",
            source_scope: "site_dir",
          },
        ],
        initialOtherDbs: [],
        onImported: vi.fn(),
      })
    );

    expect(html).toContain("Import / Replace Database");
    expect(html).toContain("https://shop.local");
    expect(html).toContain("dump.sql.gz");
    expect(html).toContain("https://old-shop.com");
    expect(html).toContain("Import Selected Database");
  });
});
