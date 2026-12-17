import { describe, it, expect, beforeEach, afterEach } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import SiteWorkspaceShell from "../components/SiteWorkspaceShell";
import { MetricInfoTip } from "../components/FieldHelp";

describe("SiteWorkspaceShell & MetricInfoTip", () => {
  const sampleSite = {
    id: "site-123",
    domain: "shop.local",
    runtime: "php",
    status: "active",
    ssl_enabled: true,
    php_version: "8.4",
    php_preset: "wordpress",
  };

  let hadWindow = false;
  let originalDockpanel: unknown;

  beforeEach(() => {
    hadWindow = typeof (globalThis as any).window !== "undefined";
    if (!hadWindow) {
      (globalThis as any).window = globalThis;
    }
    originalDockpanel = (globalThis as any).window.__DOCKPANEL__;
  });

  afterEach(() => {
    if (originalDockpanel !== undefined) {
      (globalThis as any).window.__DOCKPANEL__ = originalDockpanel;
    } else if ((globalThis as any).window) {
      delete (globalThis as any).window.__DOCKPANEL__;
    }
    if (!hadWindow) {
      delete (globalThis as any).window;
    }
  });

  it("renders identical pinned header and persistent SiteSubNav across overview and files tabs", () => {
    const overviewHtml = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/sites/site-123"] },
        React.createElement(
          SiteWorkspaceShell,
          { siteId: "site-123", site: sampleSite, activeSection: "overview", isWordPress: true },
          React.createElement("div", null, "Overview body")
        )
      )
    );

    const filesHtml = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/sites/site-123/files"] },
        React.createElement(
          SiteWorkspaceShell,
          { siteId: "site-123", site: sampleSite, activeSection: "files", isWordPress: true },
          React.createElement("div", null, "Files body")
        )
      )
    );

    for (const html of [overviewHtml, filesHtml]) {
      expect((html.match(/<h1\b/g) ?? []).length).toBe(1);
      expect(html).toContain("shop.local");
      expect(html).toContain("PHP 8.4");
      expect(html).toContain("wordpress");
      expect(html).toContain("Overview");
      expect(html).toContain("WordPress");
      expect(html).toContain("Files");
      expect(html).toContain("Backups");
      expect(html).toContain("Config");
      expect(html).toContain("Logs");
    }
    expect(filesHtml).toContain("Files body");

    const wordpressHtml = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/sites/site-123/wordpress"] },
        React.createElement(
          SiteWorkspaceShell,
          { siteId: "site-123", site: sampleSite, activeSection: "wordpress", isWordPress: true },
          React.createElement("div", null, "WordPress body")
        )
      )
    );
    expect((wordpressHtml.match(/<h1\b/g) ?? []).length).toBe(1);
    expect(wordpressHtml).toContain("WordPress body");
  });

  it("keeps WordPress tab visible when php_preset is not wordpress if site.is_wordpress or isWordPress prop is true", () => {
    const viaSiteFlag = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/sites/site-123/files"] },
        React.createElement(
          SiteWorkspaceShell,
          {
            siteId: "site-123",
            site: { ...sampleSite, php_preset: "generic", is_wordpress: true },
            activeSection: "files",
          },
          React.createElement("div", null, "Body")
        )
      )
    );
    expect(viaSiteFlag).toContain("WordPress");
    expect(viaSiteFlag).toContain("tab=wordpress");

    const viaProp = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/sites/site-123/files"] },
        React.createElement(
          SiteWorkspaceShell,
          {
            siteId: "site-123",
            site: { ...sampleSite, php_preset: "generic", is_wordpress: false },
            activeSection: "files",
            isWordPress: true,
          },
          React.createElement("div", null, "Body")
        )
      )
    );
    expect(viaProp).toContain("WordPress");
    expect(viaProp).toContain("tab=wordpress");
  });

  it("uses activePort and sslPort for Visit Site links in desktop mode when provided", () => {
    (globalThis as any).window.__DOCKPANEL__ = {};

    const httpHtml = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/sites/site-123/files"] },
        React.createElement(
          SiteWorkspaceShell,
          {
            siteId: "site-123",
            site: { ...sampleSite, ssl_enabled: false },
            activeSection: "files",
            activePort: 8080,
            sslPort: null,
          },
          React.createElement("div", null, "Body")
        )
      )
    );
    expect(httpHtml).toContain("http://shop.local:8080");

    const httpsHtml = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/sites/site-123/files"] },
        React.createElement(
          SiteWorkspaceShell,
          {
            siteId: "site-123",
            site: { ...sampleSite, ssl_enabled: true },
            activeSection: "files",
            activePort: 8080,
            sslPort: 8443,
          },
          React.createElement("div", null, "Body")
        )
      )
    );
    expect(httpsHtml).toContain("https://shop.local:8443");
  });

  it("renders accessible MetricInfoTip button with aria-label", () => {
    const html = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(MetricInfoTip, {
          label: "Site Health Score",
          description: "Composite score across SSL, backups, and uptime.",
          items: ["SSL active", "Backup within 7d"],
          ctaLabel: "Open Backups",
          ctaTo: "/sites/site-123/backups",
        })
      )
    );
    expect(html).toContain('aria-label="Explain Site Health Score"');
    expect(html).toContain('aria-expanded="false"');
  });
});
