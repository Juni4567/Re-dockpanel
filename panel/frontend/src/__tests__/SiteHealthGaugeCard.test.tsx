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
              { id: "php_memory", label: "PHP Memory Limit", passed: false, points: 0, max_points: 20, detail: "Memory is 64MB — raise to 256MB.", fix_action: "raise_memory", fix_label: "Set 256MB", auto_fixable: true },
              { id: "https_enabled", label: "Local HTTPS Enabled", passed: true, points: 20, max_points: 20, detail: "HTTPS active.", auto_fixable: false },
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

  it("hides Fix All Settings when only provision_ssl (auto_fixable: false or omitted) is failing while keeping Provision SSL", () => {
    const baseProps = {
      siteId: "site-cloud-1",
      healthSummary: null,
      liveProbe: null,
      probing: false,
      fixingAction: null,
      onRunProbe: () => {},
      onFixSetting: () => {},
      onNavigateTab: () => {},
    };

    const htmlFalse = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(SiteHealthGaugeCard, {
          ...baseProps,
          settingsScore: {
            score: 80,
            grade: "B",
            failing_count: 1,
            checks: [
              {
                id: "https_enabled",
                label: "HTTPS / SSL Enabled",
                passed: false,
                points: 0,
                max_points: 20,
                detail: "Site serves plain HTTP — enable Let's Encrypt SSL.",
                fix_action: "provision_ssl",
                fix_label: "Provision SSL",
                auto_fixable: false,
              },
            ],
          },
        })
      )
    );

    expect(htmlFalse).not.toContain("Fix All Settings");
    expect(htmlFalse).toContain("Provision SSL");

    const htmlMissingFlag = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(SiteHealthGaugeCard, {
          ...baseProps,
          settingsScore: {
            score: 80,
            grade: "B",
            failing_count: 1,
            checks: [
              {
                id: "https_enabled",
                label: "HTTPS / SSL Enabled",
                passed: false,
                points: 0,
                max_points: 20,
                detail: "Site serves plain HTTP — enable Let's Encrypt SSL.",
                fix_action: "provision_ssl",
                fix_label: "Provision SSL",
              },
            ],
          },
        })
      )
    );

    expect(htmlMissingFlag).not.toContain("Fix All Settings");
    expect(htmlMissingFlag).toContain("Provision SSL");
  });

  it("renders Fix All Settings when raise_memory (auto_fixable: true) is failing", () => {
    const html = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(SiteHealthGaugeCard, {
          siteId: "site-cloud-2",
          healthSummary: null,
          settingsScore: {
            score: 90,
            grade: "A",
            failing_count: 1,
            checks: [
              {
                id: "php_memory",
                label: "PHP Memory Limit",
                passed: false,
                points: 10,
                max_points: 20,
                detail: "PHP memory_limit is 128MB — recommend >= 256MB.",
                fix_action: "raise_memory",
                fix_label: "Set 256MB",
                auto_fixable: true,
              },
            ],
          },
          liveProbe: null,
          probing: false,
          fixingAction: null,
          onRunProbe: () => {},
          onFixSetting: () => {},
          onNavigateTab: () => {},
        })
      )
    );

    expect(html).toContain("Fix All Settings");
    expect(html).toContain("Set 256MB");
  });
});
