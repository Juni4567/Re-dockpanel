import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import SiteDevToolsStrip, {
  updateSiteXdebugMode,
  generateVscodeXdebugConfig,
  saveSiteAsBlueprint,
  setSiteStagingSafeMode,
  setSiteMultisiteMode,
  syncSiteMultisiteHosts,
} from "../components/SiteDevToolsStrip";

const { postMock, putMock } = vi.hoisted(() => ({
  postMock: vi.fn(),
  putMock: vi.fn(),
}));

vi.mock("../api", () => ({
  api: {
    get: vi.fn(),
    post: postMock,
    put: putMock,
  },
}));

describe("SiteDevToolsStrip (Xdebug & Blueprints)", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    putMock.mockResolvedValue({ ok: true, mode: "debug", port: 9003 });
    postMock.mockResolvedValue({ ok: true, id: "agency-wp", name: "Agency WP", path: ".vscode/launch.json" });
  });

  it("renders Xdebug selector, VS Code generator, and Save as Blueprint for PHP sites", () => {
    const html = renderToString(
      React.createElement(SiteDevToolsStrip, {
        siteId: "s1",
        domain: "shop.local",
        runtime: "php",
        initialXdebug: { mode: "debug", port: 9003, php_version: "8.3", installed: true },
      })
    );
    expect(html).toContain("Xdebug");
    expect(html).toContain("Step Debug");
    expect(html).toContain("Generate VS Code Debug");
    expect(html).toContain("Save as Blueprint");
  });

  it("calls Xdebug update, VS Code config, and Blueprint creation endpoints", async () => {
    await updateSiteXdebugMode("s1", "debug", 9003);
    expect(putMock).toHaveBeenCalledWith("/sites/s1/xdebug", {
      mode: "debug",
      port: 9003,
      auto_install: true,
    });

    await generateVscodeXdebugConfig("s1");
    expect(postMock).toHaveBeenCalledWith("/sites/s1/xdebug/vscode-config", {});

    await saveSiteAsBlueprint("s1", "Agency WP", "Standard");
    expect(postMock).toHaveBeenCalledWith("/desktop/blueprints", {
      site_id: "s1",
      name: "Agency WP",
      description: "Standard",
    });

    await setSiteStagingSafeMode("s1", true);
    expect(putMock).toHaveBeenCalledWith("/sites/s1/staging-safe-mode", { enabled: true });

    await setSiteMultisiteMode("s1", "subdomain");
    expect(putMock).toHaveBeenCalledWith("/sites/s1/multisite", { mode: "subdomain" });

    await syncSiteMultisiteHosts("s1");
    expect(postMock).toHaveBeenCalledWith("/sites/s1/multisite/sync-hosts", {});
  });

  it("renders Staging Safe Mode & Multisite controls for WordPress sites", () => {
    const html = renderToString(
      React.createElement(SiteDevToolsStrip, {
        siteId: "wp1",
        domain: "network.test",
        runtime: "php",
        phpPreset: "wordpress",
        initialStagingSafeMode: true,
        initialMultisiteMode: "subdomain",
      })
    );
    expect(html).toContain("Staging Safe Mode: ON");
    expect(html).toContain("Multisite");
    expect(html).toContain("Sync Subsites Hosts");

    const htmlByFlag = renderToString(
      React.createElement(SiteDevToolsStrip, {
        siteId: "wp2",
        domain: "detected.test",
        runtime: "php",
        phpPreset: "generic",
        isWordPress: true,
      })
    );
    expect(htmlByFlag).toContain("Staging Safe Mode");
    expect(htmlByFlag).toContain("Multisite");
  });
});
