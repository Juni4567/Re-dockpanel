import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
// @ts-ignore -- @types/node is not in frontend devDependencies
import fs from "node:fs";
import ChangeDomainModal, {
  buildImpactChecklist,
  buildNewDomainUrl,
  buildRenamePayload,
  canConfirmRename,
  extractRollbackInfo,
  type RenamePreflightResult,
} from "../components/ChangeDomainModal";
import { ApiError } from "../api";

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    api: {
      post: vi.fn(),
      put: vi.fn(),
    },
  };
});

function readSource(relativePath: string): string {
  return fs.readFileSync(new URL(relativePath, import.meta.url), "utf-8") as string;
}

describe("ChangeDomainModal", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders nothing when closed", () => {
    const html = renderToStaticMarkup(
      React.createElement(ChangeDomainModal, {
        isOpen: false,
        onClose: vi.fn(),
        site: { id: "site-1", domain: "shop.test", ssl_enabled: true },
        isDesktop: true,
        onRenamed: vi.fn(),
      })
    );
    expect(html).toBe("");
  });

  it("renders guided Change Site Domain dialog using Modal in Desktop and Cloud modes", () => {
    const desktopHtml = renderToStaticMarkup(
      React.createElement(ChangeDomainModal, {
        isOpen: true,
        onClose: vi.fn(),
        site: { id: "site-1", domain: "shop.test", ssl_enabled: true },
        isDesktop: true,
        onRenamed: vi.fn(),
      })
    );
    expect(desktopHtml).toContain('role="dialog"');
    expect(desktopHtml).toContain('aria-modal="true"');
    expect(desktopHtml).toContain("Change Site Domain");
    expect(desktopHtml).toContain("shop.test");
    expect(desktopHtml).toContain("Check Impact");
    expect(desktopHtml).toContain('placeholder="new-site.test"');

    const cloudHtml = renderToStaticMarkup(
      React.createElement(ChangeDomainModal, {
        isOpen: true,
        onClose: vi.fn(),
        site: { id: "site-2", domain: "old.example.com", ssl_enabled: false },
        isDesktop: false,
        onRenamed: vi.fn(),
      })
    );
    expect(cloudHtml).toContain('role="dialog"');
    expect(cloudHtml).toContain("old.example.com");
    expect(cloudHtml).toContain('placeholder="new-domain.com"');
  });

  it("requires typed confirmation of current domain (case-insensitive, trimmed)", () => {
    expect(canConfirmRename("", "Example.COM")).toBe(false);
    expect(canConfirmRename("other.com", "example.com")).toBe(false);
    expect(canConfirmRename("  EXAMPLE.COM ", "example.com")).toBe(true);
  });

  it("builds separate Desktop and Cloud PUT payloads and impact checklists", () => {
    expect(
      buildRenamePayload({
        newDomain: "new.test",
        isDesktop: true,
        createBackup: true,
        moveDirectory: true,
        rewriteUrls: true,
        sslEnabled: true,
        regenerateSsl: true,
        reissueSsl: false,
        addOldDomainRedirect: true,
      })
    ).toEqual({
      new_domain: "new.test",
      create_backup: true,
      move_directory: true,
      rewrite_urls: true,
      regenerate_ssl: true,
    });

    expect(
      buildRenamePayload({
        newDomain: "new.example.com",
        isDesktop: false,
        createBackup: false,
        moveDirectory: true,
        rewriteUrls: false,
        sslEnabled: true,
        regenerateSsl: true,
        reissueSsl: true,
        addOldDomainRedirect: true,
      })
    ).toEqual({
      new_domain: "new.example.com",
      create_backup: false,
      move_directory: true,
      rewrite_urls: false,
      reissue_ssl: true,
      add_old_domain_redirect: true,
    });

    const preflight: RenamePreflightResult = {
      valid: true,
      current_domain: "old.test",
      normalized_domain: "new.test",
      is_custom_root: false,
      default_move_directory: true,
      wordpress_detected: true,
      is_multisite: false,
      env_file_detected: true,
      ssl_enabled: true,
      blockers: [],
      warnings: [],
      impacts: {
        backups_count: 2,
        logs_count: 3,
        mail_count: 4,
        has_password_protection: true,
        active_tunnel: true,
        active_bg_processes: 1,
        has_vscode_launch: true,
      },
    };
    const checklist = buildImpactChecklist(preflight, true);
    const byKey = new Map(checklist.map((c) => [c.key, c]));
    expect(byKey.get("backups")?.detail).toContain("2 archive(s)");
    expect(byKey.get("logs")?.detail).toContain("3 log file(s)");
    expect(byKey.get("mail_catcher")?.detail).toContain("4 captured message(s)");
    expect(byKey.get("vscode")?.active).toBe(true);
    expect(byKey.get("tunnel")?.active).toBe(true);
    expect(byKey.get("bg_processes")?.detail).toContain("1 running");

    const cloudChecklist = buildImpactChecklist(
      {
        ...preflight,
        impacts: {
          has_waf_modsec: true,
          has_redirects: true,
          has_wp_hardening: true,
          has_fastcgi_cache: true,
        },
      },
      false
    );
    const cloudByKey = new Map(cloudChecklist.map((c) => [c.key, c]));
    expect(cloudByKey.get("waf_modsec")?.active).toBe(true);
    expect(cloudByKey.get("redirects")?.active).toBe(true);
    expect(cloudByKey.get("wp_hardening")?.active).toBe(true);
    expect(cloudByKey.get("fastcgi_cache")?.active).toBe(true);
  });

  it("extracts Desktop rollback_errors and Cloud rollback_error details from ApiError", () => {
    const desktopErr = new ApiError(500, "Failed", undefined, {
      error: "Database write failed",
      rolled_back: true,
      rollback_errors: ["warning-1"],
      steps: [{ step: "move_dir", status: "done", detail: "Moved" }],
    });
    expect(extractRollbackInfo(desktopErr)).toEqual({
      message: "Database write failed",
      rolledBack: true,
      rollbackErrors: ["warning-1"],
      steps: [{ step: "move_dir", status: "done", detail: "Moved" }],
    });

    const cloudErr = new ApiError(500, "Failed", undefined, {
      error: "DB failure",
      rolled_back: false,
      rollback_error: "Agent rollback timed out",
    });
    expect(extractRollbackInfo(cloudErr)).toEqual({
      message: "DB failure",
      rolledBack: false,
      rollbackErrors: ["Agent rollback timed out"],
      steps: [],
    });

    expect(buildNewDomainUrl("site.test", true, true, 8080, 8443)).toBe("https://site.test:8443");
    expect(buildNewDomainUrl("site.com", false, true, 8080, 8443)).toBe("https://site.com");
  });

  it("wires ChangeDomainModal and SiteDetail.tsx safely (preflight before rename, isClient gate, Config card, refetch)", () => {
    const modalSrc = readSource("../components/ChangeDomainModal.tsx");
    const preflightIdx = modalSrc.indexOf("/domain/preflight");
    const putDomainIdx = modalSrc.indexOf("`/sites/${site.id}/domain`, payload");
    expect(preflightIdx).toBeGreaterThan(-1);
    expect(putDomainIdx).toBeGreaterThan(preflightIdx);
    expect(modalSrc).toContain('import Modal from "./Modal"');
    expect(modalSrc).toContain("canConfirmRename");
    expect(modalSrc).toContain("showGlobalNotification");

    const siteDetailSrc = readSource("../pages/SiteDetail.tsx");
    expect(siteDetailSrc).toContain("ChangeDomainModal");
    expect(siteDetailSrc).toMatch(/\{?\(!isClient \|\| desktop\)[\s\S]*?Rename/);
    expect(siteDetailSrc).toMatch(/activeSiteTab === "config" && \(!isClient \|\| desktop\)/);
    expect(siteDetailSrc).toContain("clearApiCache()");
    expect(siteDetailSrc).toContain("await fetchSite()");
    expect(siteDetailSrc).not.toContain("setSite(s => s ? { ...s, domain:");
  });
});
