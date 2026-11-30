import { describe, it, expect, beforeEach, afterEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import AgentExposureCard from "../components/AgentExposureCard";

describe("AgentExposureCard", () => {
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

  it("renders PATH exposure toggle, runtime.json path, PHP/MariaDB shims summary, and MCP config snippet", () => {
    const html = renderToString(
      React.createElement(AgentExposureCard, {
        initialRuntime: {
          manifest_path: "C:\\Users\\dev\\DockPanel\\runtime.json",
          manifest: {
            schema_version: 1,
            updated_at: "2026-11-30T08:00:00Z",
            dockpanel_dir: "C:\\Users\\dev\\DockPanel",
            shims_dir: "C:\\Users\\dev\\DockPanel\\bin\\shims",
            path_exposed: true,
            api_port: 54321,
            api_url: "http://127.0.0.1:54321/api",
            default_php_version: "8.3",
            php: {
              "8.3": { version: "8.3", php_exe: "C:\\Users\\dev\\DockPanel\\bin\\php\\8.3\\php.exe" },
              "8.1": { version: "8.1", php_exe: "C:\\Users\\dev\\DockPanel\\bin\\php\\8.1\\php.exe" },
            },
            mariadb: {
              installed: true,
              running: true,
              host: "127.0.0.1",
              port: 3306,
              user: "root",
            },
            sites: [],
          },
          mcp_config: {
            mcpServers: {
              dockpanel: {
                command: "C:\\Users\\dev\\DockPanel\\bin\\shims\\dockpanel.exe",
                args: ["mcp"],
              },
            },
          },
        },
      })
    );

    expect(html).toContain("Local CLI &amp; AI Agent Exposure");
    expect(html).toContain("Expose PHP versions, MariaDB &amp; dockpanel CLI in Windows PATH");
    expect(html).toContain("C:\\Users\\dev\\DockPanel\\runtime.json");
    expect(html).toContain("C:\\Users\\dev\\DockPanel\\bin\\shims");
    expect(html).toContain("php83");
    expect(html).toContain("php81");
    expect(html).toContain("127.0.0.1:3306");
    expect(html).toContain("Copy MCP Config");
    expect(html).toContain("Resync Shims");
  });
});
