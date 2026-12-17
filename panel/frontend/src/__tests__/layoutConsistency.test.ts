import { describe, it, expect } from "vitest";
// @ts-ignore -- @types/node is not in frontend devDependencies
import fs from "node:fs";

function readSource(relativePath: string): string {
  return fs.readFileSync(new URL(relativePath, import.meta.url), "utf-8") as string;
}

describe("layout & header consistency", () => {
  it("omits inner <h1> tags in site-workspace sub-pages (SiteWorkspaceShell owns the sole <h1>)", () => {
    for (const file of [
      "../pages/Files.tsx",
      "../pages/Backups.tsx",
      "../pages/Deploy.tsx",
      "../pages/Crons.tsx",
      "../pages/WordPress.tsx",
    ]) {
      const src = readSource(file);
      expect(src, `${file} should not contain <h1`).not.toMatch(/<h1[\s>]/);
      expect(src, `${file} should use SiteWorkspaceShell`).toContain("<SiteWorkspaceShell");
    }
  });

  it("does not fall back unconditionally to /var/www/ in Files.tsx on Desktop", () => {
    const filesSrc = readSource("../pages/Files.tsx");
    expect(filesSrc).toContain('desktop ? "Site root"');
    expect(filesSrc).toMatch(/desktop\s*\?\s*["']Site root["']\s*:[\s\S]*\/var\/www\//);
  });

  it("wraps standalone WordPressPanel in SiteWorkspaceShell, hides duplicate chrome when embedded, and uses a button for toolkit modal trigger", () => {
    const wpSrc = readSource("../pages/WordPress.tsx");
    expect(wpSrc).toContain('activeSection="wordpress"');
    expect(wpSrc).not.toContain("<Breadcrumbs");
    expect(wpSrc).not.toContain("<SiteSubNav");
    expect(wpSrc).not.toMatch(/<div\s+onClick=\{\(\)\s*=>\s*setShowWpToolkitModal\(true\)\}/);
    expect(wpSrc).toMatch(/<button[\s\S]*?onClick=\{\(\)\s*=>\s*setShowWpToolkitModal\(true\)\}/);
    expect(wpSrc).toMatch(/\{!embedded\s*&&\s*\([\s\S]*?<SiteThumbnail/);
    expect(wpSrc).toMatch(/\{!embedded\s*&&\s*\([\s\S]*?Visit Site/);
  });

  it("places Dashboard .page-header outside the padded body wrapper so sticky header sits flush", () => {
    const dashSrc = readSource("../pages/Dashboard.tsx");
    expect(dashSrc).not.toMatch(/<div\s+className="p-4 sm:p-6 lg:p-8 animate-fade-up">\s*<div\s+className="page-header">/);
    expect(dashSrc).toMatch(/<div\s+className="animate-fade-up">\s*<div\s+className="page-header">/);
  });

  it("uses .page-header and .page-header-title consistently across pages and loading skeletons", () => {
    for (const file of [
      "../pages/Logs.tsx",
      "../pages/System.tsx",
      "../pages/WordPressToolkit.tsx",
      "../pages/Mail.tsx",
      "../pages/Settings.tsx",
      "../pages/Security.tsx",
      "../pages/Dns.tsx",
      "../components/DesktopMailCatcher.tsx",
    ]) {
      const src = readSource(file);
      expect(src, `${file} should use .page-header`).toContain('className="page-header');
      expect(src, `${file} should use .page-header-title`).toContain('className="page-header-title"');
      expect(
        src,
        `${file} should not retain tiny uppercase mono <h1> headers`
      ).not.toMatch(/<h1\s+className="[^"]*text-sm font-medium text-dark-300 uppercase font-mono tracking-widest/);
    }

    // Loading skeletons on Mail, Settings, Security, Dns, WordPressToolkit must also use .page-header
    for (const file of [
      "../pages/Mail.tsx",
      "../pages/Settings.tsx",
      "../pages/Security.tsx",
      "../pages/Dns.tsx",
      "../pages/WordPressToolkit.tsx",
    ]) {
      const src = readSource(file);
      const headerMatches = src.match(/className="page-header"/g) ?? [];
      expect(headerMatches.length, `${file} should render .page-header in both loading and loaded states`).toBeGreaterThanOrEqual(2);
    }
  });

  it("uses consistent rounded-lg border-dark-600 outer cards in WordPressToolkit and DesktopMailCatcher", () => {
    const wptSrc = readSource("../pages/WordPressToolkit.tsx");
    expect(wptSrc).not.toContain("rounded-xl");

    const dmcSrc = readSource("../components/DesktopMailCatcher.tsx");
    expect(dmcSrc).toContain(
      'className="bg-dark-900 border border-dark-600 rounded-lg overflow-hidden grid grid-cols-1 md:grid-cols-12 xl:grid-cols-12 min-h-[620px]"'
    );
  });

  it("contains no native browser dialog calls (alert/confirm/prompt) in pages or components", () => {
    const files: URL[] = [];
    const walk = (dirUrl: URL) => {
      for (const entry of fs.readdirSync(dirUrl, { withFileTypes: true })) {
        if (entry.name === "__tests__") continue;
        const child = new URL(entry.isDirectory() ? `${entry.name}/` : entry.name, dirUrl);
        if (entry.isDirectory()) {
          walk(child);
        } else if (/\.(ts|tsx)$/.test(entry.name)) {
          files.push(child);
        }
      }
    };
    walk(new URL("../pages/", import.meta.url));
    walk(new URL("../components/", import.meta.url));
    expect(files.length).toBeGreaterThan(20);
    for (const fileUrl of files) {
      const src = fs.readFileSync(fileUrl, "utf-8") as string;
      const stripped = src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(?<!:)\/\/.*$/gm, "");
      expect(stripped, `${fileUrl.pathname} should not call window.confirm/alert/prompt`).not.toMatch(
        /\bwindow\.(confirm|alert|prompt)\s*\(/
      );
      expect(stripped, `${fileUrl.pathname} should not call bare confirm/alert/prompt`).not.toMatch(
        /(?<![.\w$])(confirm|alert|prompt)\s*\(/
      );
    }
  });

  it("migrates all Apps.tsx modals to the shared Modal primitive (zero hand-rolled fixed inset-0 overlays)", () => {
    const appsSrc = readSource("../pages/Apps.tsx");
    expect(appsSrc).toContain('import Modal from "../components/Modal"');
    expect(appsSrc).not.toMatch(/\bfixed\s+inset-0\b/);
    const modalCount = (appsSrc.match(/<Modal\b/g) ?? []).length;
    expect(modalCount).toBeGreaterThanOrEqual(11);
  });

  it("imports and renders MetricInfoTip across all 10 operational and site-workspace pages", () => {
    for (const page of [
      "WordPress",
      "Databases",
      "Security",
      "Dns",
      "Logs",
      "Files",
      "Backups",
      "Deploy",
      "Crons",
      "Updates",
    ]) {
      const src = readSource(`../pages/${page}.tsx`);
      expect(src, `${page}.tsx should import MetricInfoTip`).toMatch(/import\s*\{[^}]*\bMetricInfoTip\b[^}]*\}\s*from\s*["']\.\.\/components\/FieldHelp["']/);
      expect(src, `${page}.tsx should render <MetricInfoTip`).toMatch(/<MetricInfoTip\b/);
      expect(src, `${page}.tsx must not nest MetricInfoTip inside <button> or <a>`).not.toMatch(
        /<(?:button|a)\b[^>]*>(?:(?!<\/(?:button|a)>)[\s\S])*?<MetricInfoTip\b/
      );
    }
  });

  it("surfaces initial load failures in Updates.tsx with an inline error banner and Retry button", () => {
    const updatesSrc = readSource("../pages/Updates.tsx");
    expect(updatesSrc).not.toMatch(/Promise\.all\([\s\S]{0,400}\/system\/updates\/count[\s\S]{0,400}\.catch\(\(\)\s*=>\s*\{\s*\}\)/);
    expect(updatesSrc).toMatch(/catch\s*\([^)]*\)\s*\{[\s\S]{0,200}setError\(/);
    expect(updatesSrc).toContain("Failed to load updates");
    expect(updatesSrc).toMatch(/<button[\s\S]*?>[\s\S]*?Retry[\s\S]*?<\/button>/);
  });

  it("does not nest Rollback or Explain with AI buttons inside the GitDeploys row expand button", () => {
    const gitDeploysSrc = readSource("../pages/GitDeploys.tsx");
    const rowMatch = gitDeploysSrc.match(
      /history\.map\([\s\S]*?expandedLog === entry\.id && entry\.output/
    );
    expect(rowMatch).not.toBeNull();
    const rowMarkup = rowMatch![0];
    const expandStart = rowMarkup.indexOf("setExpandedLog(expandedLog === entry.id");
    expect(expandStart).toBeGreaterThan(-1);
    const firstCloseBtn = rowMarkup.indexOf("</button>", expandStart);
    expect(firstCloseBtn).toBeGreaterThan(expandStart);
    const expandBody = rowMarkup.slice(expandStart, firstCloseBtn);
    expect(expandBody).not.toContain("<button");
    expect(expandBody).not.toContain("Rollback");
    expect(expandBody).not.toContain("Explain with AI");
  });

  it("has zero bg-rust-500 text-dark-950 low-contrast pairings in panel/frontend/src", () => {
    const files: URL[] = [];
    const walk = (dirUrl: URL) => {
      for (const entry of fs.readdirSync(dirUrl, { withFileTypes: true })) {
        if (entry.name === "__tests__") continue;
        const child = new URL(entry.isDirectory() ? `${entry.name}/` : entry.name, dirUrl);
        if (entry.isDirectory()) {
          walk(child);
        } else if (/\.(ts|tsx)$/.test(entry.name)) {
          files.push(child);
        }
      }
    };
    walk(new URL("../", import.meta.url));
    expect(files.length).toBeGreaterThan(20);
    for (const fileUrl of files) {
      const src = fs.readFileSync(fileUrl, "utf-8") as string;
      expect(src, `${fileUrl.pathname} should not pair bg-rust-500 with text-dark-950`).not.toMatch(
        /bg-rust-500[^"`\n]*text-dark-950|text-dark-950[^"`\n]*bg-rust-500/
      );
    }
  });

  it("imports and renders MetricInfoTip outside <button>/<a> across the 6 newly tipped pages", () => {
    for (const page of [
      "Sites",
      "Apps",
      "Monitoring",
      "Alerts",
      "BackupOrchestrator",
      "ResellerDashboard",
    ]) {
      const src = readSource(`../pages/${page}.tsx`);
      expect(src, `${page}.tsx should import MetricInfoTip`).toMatch(
        /import\s*\{[^}]*\bMetricInfoTip\b[^}]*\}\s*from\s*["']\.\.\/components\/FieldHelp["']/
      );
      expect(src, `${page}.tsx should render <MetricInfoTip`).toMatch(/<MetricInfoTip\b/);
      expect(src, `${page}.tsx must not nest MetricInfoTip inside <button> or <a>`).not.toMatch(
        /<(?:button|a)\b[^>]*>(?:(?!<\/(?:button|a)>)[\s\S])*?<MetricInfoTip\b/
      );
    }
  });

  it("surfaces fetchAlerts errors in Alerts.tsx with an inline Retry banner and suppresses the empty-alerts state", () => {
    const alertsSrc = readSource("../pages/Alerts.tsx");
    expect(alertsSrc).toMatch(/catch\s*\([^)]*\)\s*\{[\s\S]{0,200}setError\(/);
    expect(alertsSrc).toContain('role="alert"');
    expect(alertsSrc).toMatch(/<button[\s\S]*?>[\s\S]*?Retry[\s\S]*?<\/button>/);
    expect(alertsSrc).toMatch(/loading\s*\?\s*\([\s\S]*?\)\s*:\s*error\s*\?\s*null\s*:\s*alerts\.length === 0/);
  });

  it("does not emit unconditional /var/www/ fallback strings on Desktop in Sites.tsx", () => {
    const sitesSrc = readSource("../pages/Sites.tsx");
    const rawFallbacks = sitesSrc.match(/\/var\/www\//g) ?? [];
    const guardedFallbacks = sitesSrc.match(/isDesktopApp\(\)\s*\?\s*["']Site root["']\s*:\s*`\/var\/www\//g) ?? [];
    expect(rawFallbacks.length).toBeGreaterThan(0);
    expect(guardedFallbacks.length).toBe(rawFallbacks.length);
  });

  it("offsets global toast notifications above the Desktop readiness banner", () => {
    const notifSrc = readSource("../context/NotificationContext.tsx");
    expect(notifSrc).toMatch(/import\s*\{[^}]*\bisDesktopApp\b[^}]*\}\s*from\s*["']\.\.\/utils\/desktop["']/);
    expect(notifSrc).toMatch(/isDesktopApp\(\)\s*\?\s*["']bottom-14["']\s*:\s*["']bottom-5["']/);
  });

  it("passes embedded prop from Monitoring and Integrations and standardizes .page-header across workspace pages", () => {
    const monitoringSrc = readSource("../pages/Monitoring.tsx");
    expect(monitoringSrc).toContain("<MonitorsContent embedded");
    expect(monitoringSrc).toContain("<AlertsContent embedded");
    expect(monitoringSrc).toContain("<IncidentManagementContent embedded");

    const integrationsSrc = readSource("../pages/Integrations.tsx");
    expect(integrationsSrc).toContain("<WebhookGatewayContent embedded");
    expect(integrationsSrc).toContain("<ExtensionsContent embedded");

    for (const file of [
      "../pages/Monitoring.tsx",
      "../pages/Integrations.tsx",
      "../pages/BackupOrchestrator.tsx",
      "../pages/Cdn.tsx",
      "../pages/Notifications.tsx",
      "../pages/Migration.tsx",
      "../pages/ResellerDashboard.tsx",
      "../pages/ResellerUsers.tsx",
      "../pages/ContainerPolicies.tsx",
      "../pages/Terminal.tsx",
    ]) {
      const src = readSource(file);
      expect(src, `${file} should use .page-header`).toContain('className="page-header');
      expect(src, `${file} should use .page-header-title`).toContain('className="page-header-title');
    }
  });

  it("uses .page-header in SecretsManager, fixes Servers executeDelete closure & middot literal, and passes noopener,noreferrer in Databases", () => {
    const secretsSrc = readSource("../pages/SecretsManager.tsx");
    expect(secretsSrc).toContain('className="page-header"');
    expect(secretsSrc).toContain('className="page-header-title"');
    expect((secretsSrc.match(/className="page-header"/g) ?? []).length).toBeGreaterThanOrEqual(2);
    expect(secretsSrc).toContain("ConfirmDialog");

    const serversSrc = readSource("../pages/Servers.tsx");
    expect(serversSrc).toMatch(/const executeDelete = useCallback\([\s\S]*?\},\s*\[pendingDelete,\s*refreshServers\]\)/);
    expect(serversSrc).not.toMatch(/`[^`\n]*&middot;[^`\n]*`/);

    const databasesSrc = readSource("../pages/Databases.tsx");
    const openCalls = databasesSrc.match(/window\.open\([\s\S]*?\);/g) ?? [];
    expect(openCalls.length).toBeGreaterThan(0);
    for (const call of openCalls) {
      expect(call).toContain("noopener,noreferrer");
    }
  });

  it("uses AuthBrandHeader across auth pages, honors prefers-reduced-motion in Dashboard useCountUp, and links directly to /sites/:id/files in Sites", () => {
    for (const file of [
      "../pages/Login.tsx",
      "../pages/Setup.tsx",
      "../pages/Register.tsx",
      "../pages/ForgotPassword.tsx",
      "../pages/VerifyEmail.tsx",
    ]) {
      const src = readSource(file);
      expect(src, `${file} should import AuthBrandHeader`).toContain("AuthBrandHeader");
      expect(src, `${file} should render <AuthBrandHeader`).toMatch(/<AuthBrandHeader\b/);
    }

    const dashSrc = readSource("../pages/Dashboard.tsx");
    expect(dashSrc).toMatch(/useCountUp[\s\S]*prefers-reduced-motion/);
    expect(dashSrc).not.toContain('to="/updates"');

    const sitesSrc = readSource("../pages/Sites.tsx");
    expect(sitesSrc).not.toContain("/files/${site.domain}");
    expect(sitesSrc).toContain("/sites/${site.id}/files");
  });
});
