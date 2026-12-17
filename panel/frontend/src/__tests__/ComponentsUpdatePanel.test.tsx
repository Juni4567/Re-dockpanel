import { describe, it, expect } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { ComponentsUpdateView } from "../components/ComponentsUpdatePanel";

describe("ComponentsUpdatePanel", () => {
  it("renders category tabs with counts, search bar, dependency hints, and Update/Install actions", () => {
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
                category: "runtimes",
                description: "PHP CLI & FastCGI runtime.",
                installed: true,
                installed_version: "8.4.5",
                latest_version: "8.4.6",
                update_available: true,
                updatable: true,
                detail: "Patch update available (8.4.5 → 8.4.6).",
                size_mb: 65,
                removable: false,
                in_use_reason: "Selected as Default PHP Version",
              },
              {
                id: "wp_cli",
                name: "WP-CLI",
                category: "devtools",
                description: "WordPress CLI toolkit.",
                installed: false,
                installed_version: null,
                latest_version: "2.12.0",
                update_available: false,
                updatable: true,
                detail: "WordPress CLI toolkit.",
                size_mb: 7,
                requires: ["php"],
              },
              {
                id: "xdebug",
                name: "Xdebug",
                category: "devtools",
                description: "PHP step debugger.",
                installed: false,
                installed_version: null,
                latest_version: "3.4.2",
                update_available: false,
                updatable: true,
                detail: "Step debugger DLL.",
                size_mb: 2,
                requires: ["php"],
              },
            ],
          },
        }),
      ),
    );

    expect(html).toContain("Modules &amp; Runtimes");
    expect(html).toContain("1 update available");
    expect(html).toContain("Runtimes");
    expect(html).toContain("Dev Tools");
    expect(html).toContain("Caching &amp; Search");
    expect(html).toContain("Security &amp; Tunnels");
    expect(html).toContain("Filter modules...");
    expect(html).toContain("v8.4.5 → v8.4.6");
    expect(html).toContain("~65 MB");
    expect(html).toContain("Requires: PHP");
    expect(html).toContain("Update");
    expect(html).toContain("Install");
  });

  it("filters by initialCategory and initialSearch, and disables Install when PHP is missing", () => {
    const html = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(ComponentsUpdateView, {
          loading: false,
          refreshing: false,
          updatingId: null,
          initialCategory: "devtools",
          initialSearch: "xdebug",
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
                category: "databases",
                installed: true,
                installed_version: "11.4.5",
                latest_version: "11.8.1",
                update_available: false,
                updatable: false,
                detail: "Bundled local SQL database server.",
                is_service: true,
                running: true,
                port: 3306,
              },
              {
                id: "xdebug",
                name: "Xdebug",
                category: "devtools",
                installed: false,
                installed_version: null,
                latest_version: "3.4.2",
                update_available: false,
                updatable: true,
                detail: "Step debugger DLL.",
                requires: ["php"],
              },
            ],
          },
        }),
      ),
    );

    expect(html).toContain("Xdebug");
    expect(html).not.toContain("MariaDB Server");
    expect(html).toContain("Install PHP first before installing Xdebug");
  });

  it("renders running service badges, external notes, and SSE install modal with ProvisionLog + Cancel", () => {
    const html = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(ComponentsUpdateView, {
          loading: false,
          refreshing: false,
          updatingId: "wp_cli",
          activeJob: {
            id: "wp_cli",
            name: "WP-CLI",
            action: "install",
            installId: "job-sse-123",
          },
          jobDone: false,
          onRefresh: () => {},
          onUpdate: () => {},
          onServiceAction: () => {},
          onUninstall: () => {},
          onCancelJob: () => {},
          snapshot: {
            checked_at: "2026-12-16T20:00:00Z",
            source: "cache",
            updates_available: 0,
            components: [
              {
                id: "mariadb",
                name: "MariaDB Server",
                category: "databases",
                installed: true,
                installed_version: "11.4.5",
                latest_version: "11.8.1",
                update_available: true,
                updatable: false,
                detail: "Bundled local SQL database server.",
                is_service: true,
                running: true,
                port: 3306,
              },
              {
                id: "redis",
                name: "Redis Cache",
                category: "caching",
                installed: true,
                installed_version: "7.2.4",
                latest_version: "8.0.0",
                update_available: true,
                updatable: false,
                detail: "Local Redis object & queue cache.",
                note: "Externally managed",
                is_service: true,
                running: false,
              },
            ],
          },
        }),
      ),
    );

    expect(html).toContain("Installed (manual upgrade)");
    expect(html).toContain("Externally managed");
    expect(html).toContain("Running");
    expect(html).toContain(":3306");
    expect(html).toContain("Stopped");
    expect(html).toContain("Installing WP-CLI");
    expect(html).toContain("Cancel");
  });

  it("renders Open links for running web UI services and Mail Catcher 1025 note on Mailpit", () => {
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
          onServiceAction: () => {},
          snapshot: {
            checked_at: "2026-12-16T20:00:00Z",
            source: "cache",
            updates_available: 0,
            mail_catcher_port: 1025,
            components: [
              {
                id: "mailpit",
                name: "Mailpit",
                category: "devtools",
                installed: true,
                installed_version: "1.22.0",
                latest_version: "1.22.0",
                update_available: false,
                updatable: true,
                detail: "Web UI 127.0.0.1:8025 · SMTP 127.0.0.1:1026",
                is_service: true,
                running: true,
                port: 8025,
              },
              {
                id: "minio",
                name: "MinIO Object Storage",
                category: "devtools",
                installed: true,
                installed_version: "2025.02.18",
                latest_version: "2025.02.18",
                update_available: false,
                updatable: true,
                detail: "S3 API 127.0.0.1:9000 · Console 127.0.0.1:9001",
                is_service: true,
                running: true,
                port: 9000,
                ui_port: 9001,
              },
            ],
          },
        }),
      ),
    );

    expect(html).toContain("http://127.0.0.1:8025");
    expect(html).toContain("http://127.0.0.1:9001");
    expect(html).toContain(">Open</a>");
    expect(html).toContain("Mail Catcher is running on :1025");
  });
});
