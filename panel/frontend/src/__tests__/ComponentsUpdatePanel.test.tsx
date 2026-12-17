import { describe, it, expect } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { ComponentsUpdateView } from "../components/ComponentsUpdatePanel";

describe("ComponentsUpdatePanel", () => {
  it("renders installed vs latest component versions and Update/Install actions", () => {
    const html = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(ComponentsUpdateView, {
          loading: false,
          refreshing: false,
          updatingId: null,
          onRefresh: () => {},
          onUpdate: () => {},
          snapshot: {
            checked_at: "2026-12-16T20:00:00Z",
            source: "live",
            updates_available: 1,
            components: [
              {
                id: "php:8.4",
                name: "PHP 8.4",
                category: "runtime",
                installed: true,
                installed_version: "8.4.5",
                latest_version: "8.4.6",
                update_available: true,
                updatable: true,
                detail: "Patch update available (8.4.5 → 8.4.6).",
              },
              {
                id: "wp_cli",
                name: "WP-CLI",
                category: "tool",
                installed: false,
                installed_version: null,
                latest_version: "2.12.0",
                update_available: false,
                updatable: true,
                detail: "WordPress CLI toolkit.",
              },
            ],
          },
        })
      )
    );

    expect(html).toContain("Managed Runtimes &amp; Components");
    expect(html).toContain("1 update available");
    expect(html).toContain("v8.4.5");
    expect(html).toContain("Latest: v8.4.6");
    expect(html).toContain("Update");
    expect(html).toContain("Install");
  });

  it("renders note when present and Installed (manual upgrade) badge for non-updatable mariadb", () => {
    const html = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(ComponentsUpdateView, {
          loading: false,
          refreshing: false,
          updatingId: null,
          onRefresh: () => {},
          onUpdate: () => {},
          snapshot: {
            checked_at: "2026-12-16T20:00:00Z",
            source: "cache",
            updates_available: 0,
            components: [
              {
                id: "mariadb",
                name: "MariaDB Server",
                category: "database",
                installed: true,
                installed_version: "11.4.5",
                latest_version: "11.8.1",
                update_available: true,
                updatable: false,
                detail: "Bundled local SQL database server.",
              },
              {
                id: "redis",
                name: "Redis Cache",
                category: "service",
                installed: true,
                installed_version: "7.2.4",
                latest_version: "8.0.0",
                update_available: true,
                updatable: false,
                detail: "Local Redis object & queue cache.",
                note: "Externally managed",
              },
            ],
          },
        })
      )
    );

    expect(html).toContain("Installed (manual upgrade)");
    expect(html).toContain("Externally managed");
  });
});
