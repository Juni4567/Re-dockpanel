import { describe, it, expect } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
// @ts-ignore -- @types/node is not in frontend devDependencies
import fs from "node:fs";

function readSource(relativePath: string): string {
  return fs.readFileSync(new URL(relativePath, import.meta.url), "utf-8") as string;
}

describe("Desktop onboarding & Sites ergonomics", () => {
  it("polishes Desktop onboarding copy, branding, step links, and card styling in Dashboard.tsx", () => {
    const dashSrc = readSource("../pages/Dashboard.tsx");

    expect(dashSrc).not.toContain("Manage local SQLite databases");
    expect(dashSrc).toContain("Manage local MariaDB or SQLite databases");
    expect(dashSrc).not.toContain("Welcome to DockPanel");
    expect(dashSrc).toContain("Re-DockPanel");

    // Desktop onboarding subtitle must be workspace-oriented (not "set up your server")
    expect(dashSrc).toContain("Complete these steps to set up your local workspace.");
    const onboardingBlockMatch = dashSrc.match(
      /const steps:\s*OnboardingStep\[\]\s*=\s*desktop([\s\S]*?)const completed\s*=/
    );
    expect(onboardingBlockMatch, "Desktop onboarding steps block should exist").toBeTruthy();
    const desktopStepsBlock = onboardingBlockMatch?.[1].split("]")[0] ?? "";
    expect(desktopStepsBlock).not.toContain("set up your server");

    // PHP step must link to /settings?tab=services and NOT reuse sites.total > 0
    const phpStepMatch = desktopStepsBlock.match(/\{\s*id:\s*"php"[^\n]+/);
    expect(phpStepMatch, "Desktop php onboarding step should exist").toBeTruthy();
    expect(phpStepMatch?.[0]).toContain('link: "/settings?tab=services"');
    expect(phpStepMatch?.[0]).not.toContain("sites.total > 0");

    // Backup step must route to /sites when no sites exist yet
    const backupStepMatch = desktopStepsBlock.match(/\{\s*id:\s*"backup"[^\n]+/);
    expect(backupStepMatch, "Desktop backup onboarding step should exist").toBeTruthy();
    expect(backupStepMatch?.[0]).toContain('sites.total > 0 ? "/backups" : "/sites"');

    // Step cards and number badges upgraded from sharp / text-[8px]
    const onboardingStart = dashSrc.indexOf("const steps: OnboardingStep[]");
    const onboardingEnd = dashSrc.indexOf("{isAdmin && !system ? (");
    expect(onboardingStart).toBeGreaterThan(-1);
    expect(onboardingEnd).toBeGreaterThan(onboardingStart);
    const onboardingSection = dashSrc.slice(onboardingStart, onboardingEnd);
    expect(onboardingSection).toMatch(
      /desktop\s*\?\s*"Complete these steps to set up your local workspace\."\s*:\s*"Complete these steps to set up your server\."/
    );
    expect(onboardingSection).toContain("rounded-lg border p-4");
    expect(onboardingSection).not.toContain("text-[8px]");
    expect(onboardingSection).toContain("text-[10px]");
  });

  it("extracts CreateSiteModal, removes duplicate controls, and guards empty/Desktop copy in Sites.tsx", () => {
    const sitesSrc = readSource("../pages/Sites.tsx");

    expect(sitesSrc).toContain('import CreateSiteModal from "../components/CreateSiteModal"');
    expect(sitesSrc).toContain("<CreateSiteModal");
    expect(sitesSrc).toMatch(/\{showForm\s*&&\s*\(\s*<CreateSiteModal\s+open=\{showForm\}/);
    expect(sitesSrc).not.toContain("!showForm && sites.length === 0");
    expect(sitesSrc).toContain('api.post<Site>("/sites", body)');

    // Duplicate .test/.local <select> removed; suffix pill toggle retained
    expect(sitesSrc).not.toContain('id="site-domain-suffix"');
    expect(sitesSrc).toContain('setDomainSuffix(".test")');
    expect(sitesSrc).toContain('setDomainSuffix(".local")');

    // Duplicate pre-scan "Scan Local Folder" banner removed; header "Scan Local Folders" kept
    expect(sitesSrc).toContain("Scan Local Folders");
    expect(sitesSrc).not.toContain("Scan Default Websites Directory");

    // "All sites" admin scope toggle must NOT be gated on filteredSites.length
    const allSitesStart = sitesSrc.indexOf("{isAdmin && (");
    const allSitesEnd = sitesSrc.indexOf("</label>", allSitesStart);
    expect(allSitesStart).toBeGreaterThan(-1);
    const allSitesBlock = sitesSrc.slice(allSitesStart, allSitesEnd);
    expect(allSitesBlock).toContain("checked={allSites}");
    expect(allSitesBlock).toContain("All sites");
    expect(allSitesBlock).not.toContain("filteredSites.length");
    expect(sitesSrc).not.toMatch(/filteredSites\.length[\s\S]{0,600}checked=\{allSites\}/);

    // Desktop-guarded empty state and runtime hint copy
    expect(sitesSrc).toMatch(/isDesktopApp\(\)\s*\?\s*"Local PHP runtime/);
    expect(sitesSrc).toMatch(/isDesktopApp\(\)\s*\?\s*"Static HTML\/CSS\/JS files served by the local router"/);
    expect(sitesSrc).toMatch(/isDesktopApp\(\)\s*\?\s*"Create local PHP, WordPress, Laravel, Node\.js, or static sites/);
  });

  it("SSR-renders CreateSiteModal cleanly when closed and open", async () => {
    const { default: CreateSiteModal } = await import("../components/CreateSiteModal");

    const closedHtml = renderToString(
      React.createElement(CreateSiteModal, {
        open: false,
        onClose: () => {},
        title: "Create Site",
        children: React.createElement("form", null, "Hidden Form"),
      })
    );
    expect(closedHtml).toBe("");

    const openHtml = renderToString(
      React.createElement(CreateSiteModal, {
        open: true,
        onClose: () => {},
        title: "Create Site",
        children: React.createElement("form", null, "Site Domain Input"),
      })
    );
    expect(openHtml).toContain('role="dialog"');
    expect(openHtml).toContain('aria-modal="true"');
    expect(openHtml).toContain("Create Site");
    expect(openHtml).toContain("Site Domain Input");
  });

  it("formats Dashboard onboarding heading with Re-DockPanel fallback and hideBranding suppression", async () => {
    const { formatOnboardingHeading } = await import("../pages/Dashboard");

    expect(formatOnboardingHeading({ panelName: "DockPanel", hideBranding: false })).toBe(
      "Welcome to Re-DockPanel"
    );
    expect(formatOnboardingHeading({ panelName: "", hideBranding: false })).toBe(
      "Welcome to Re-DockPanel"
    );
    expect(formatOnboardingHeading({ panelName: "AcmeHost", hideBranding: false })).toBe(
      "Welcome to AcmeHost"
    );
    expect(formatOnboardingHeading({ panelName: "DockPanel", hideBranding: true })).toBe(
      "Welcome"
    );
  });
});
