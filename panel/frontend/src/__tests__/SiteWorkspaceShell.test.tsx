import { describe, it, expect } from "vitest";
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
