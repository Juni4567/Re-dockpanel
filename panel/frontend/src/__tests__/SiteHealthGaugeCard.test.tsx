import { describe, it, expect } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import SiteHealthGaugeCard from "../components/SiteHealthGaugeCard";

describe("SiteHealthGaugeCard Component", () => {
  it("renders dual radial gauges, explanations, and 1-click Fix CTAs for failing settings", () => {
    const html = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(SiteHealthGaugeCard, {
          siteId: "site-1",
          healthSummary: {
            score: 75,
            ssl_status: { enabled: true, days_until_expiry: 300 },
            backup_freshness: { last_backup: null, hours_since: null },
            uptime: { status: "up", response_time_ms: 12, monitor_enabled: true },
            checks: [
              { id: "reachability", label: "HTTP Reachability", passed: true, points: 35, max_points: 35, detail: "HTTP 200 in 12ms" },
              { id: "backup", label: "Backup Freshness", passed: false, points: 0, max_points: 25, detail: "No backups yet", fix_action: "open_backups", fix_label: "Open Backups" },
            ],
          },
          settingsScore: {
            score: 65,
            grade: "C",
            failing_count: 2,
            checks: [
              { id: "php_memory", label: "PHP Memory Limit", passed: false, points: 0, max_points: 20, detail: "Memory is 64MB — raise to 256MB.", fix_action: "raise_memory", fix_label: "Set 256MB" },
              { id: "https_enabled", label: "Local HTTPS Enabled", passed: true, points: 20, max_points: 20, detail: "HTTPS active." },
            ],
          },
          liveProbe: { healthy: true, status: 200, response_time_ms: 12 },
          probing: false,
          fixingAction: null,
          onRunProbe: () => {},
          onFixSetting: () => {},
          onNavigateTab: () => {},
        })
      )
    );

    expect(html).toContain("Site Health &amp; Settings Score");
    expect(html).toContain("75");
    expect(html).toContain("65");
    expect(html).toContain("Fix All Settings");
    expect(html).toContain("Set 256MB");
    expect(html).toContain('aria-label="Explain How Site Health is Scored (100 pts)"');
    expect(html).toContain('aria-label="Explain How Settings Score is Calculated (100 pts)"');
  });
});
