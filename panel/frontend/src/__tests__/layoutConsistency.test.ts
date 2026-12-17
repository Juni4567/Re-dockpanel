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
});
