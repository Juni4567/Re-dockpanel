import { describe, it, expect } from "vitest";
import {
  buildWpSiteUrl,
  formatSearchReplaceOutcome,
  normalizeSecurityChecks,
  normalizeWpItems,
} from "./wordpress";

describe("WordPress cross-platform normalization utilities", () => {
  it("normalizes Cloud WP-CLI plugin/theme payloads lacking slug and update_available", () => {
    const items = normalizeWpItems([
      {
        name: "akismet",
        title: "Akismet Anti-spam",
        status: "active",
        version: "5.3.0",
        update: "available",
        update_version: "5.3.2",
        auto_update: "on",
      },
      {
        name: "hello",
        status: "inactive",
        version: "1.7.2",
        update: "none",
      },
    ]);

    expect(items).toHaveLength(2);
    expect(items[0]).toMatchObject({
      slug: "akismet",
      name: "akismet",
      title: "Akismet Anti-spam",
      status: "active",
      update_available: true,
      latest_version: "5.3.2",
      auto_update: "on",
    });
    expect(items[1]).toMatchObject({
      slug: "hello",
      title: "hello",
      status: "inactive",
      update_available: false,
    });
  });

  it("normalizes Desktop plugin/theme payloads with explicit slug and latest_version", () => {
    const items = normalizeWpItems([
      {
        slug: "wordpress-seo",
        name: "wordpress-seo",
        title: "Yoast SEO",
        status: "active",
        version: "22.0",
        update_available: true,
        latest_version: "22.5",
      },
    ]);

    expect(items[0].slug).toBe("wordpress-seo");
    expect(items[0].title).toBe("Yoast SEO");
    expect(items[0].update_available).toBe(true);
    expect(items[0].latest_version).toBe("22.5");
  });

  it("normalizes both Cloud bare array and Desktop { score, checks } security check responses", () => {
    const cloudBare = [
      {
        name: "disable-file-editing",
        label: "File Editing Disabled",
        status: "fail",
        auto_fixable: true,
      },
    ];
    const desktopWrapped = {
      score: 71,
      checks: [
        {
          name: "block-php-uploads",
          label: "PHP Blocked in Uploads",
          status: "pass",
          auto_fixable: true,
        },
      ],
    };

    expect(normalizeSecurityChecks(cloudBare)).toEqual([
      {
        name: "disable-file-editing",
        label: "File Editing Disabled",
        description: undefined,
        status: "fail",
        auto_fixable: true,
        severity: undefined,
      },
    ]);
    expect(normalizeSecurityChecks(desktopWrapped)[0].name).toBe("block-php-uploads");
    expect(normalizeSecurityChecks(desktopWrapped)[0].status).toBe("pass");
    expect(normalizeSecurityChecks(null)).toEqual([]);
  });

  it("formats Cloud WP-CLI and Desktop Direct-DB search-replace responses accurately", () => {
    const cloudErr = formatSearchReplaceOutcome(
      { ok: false, dry_run: true, output: "", stderr: "WP-CLI failed: DB connection refused" },
      true
    );
    expect(cloudErr.ok).toBe(false);
    expect(cloudErr.error).toContain("DB connection refused");

    const cloudOk = formatSearchReplaceOutcome(
      { ok: true, dry_run: true, output: "wp_options\toption_value\t3" },
      true
    );
    expect(cloudOk.ok).toBe(true);
    expect(cloudOk.output).toContain("wp_options");

    const desktopOk = formatSearchReplaceOutcome(
      { ok: true, dry_run: false, matches: 4, replacements: 4, output: "wp_posts: 4 row(s)" },
      false
    );
    expect(desktopOk.ok).toBe(true);
    expect(desktopOk.replacements).toBe(4);
    expect(desktopOk.message).toContain("4 replacement(s)");
  });

  it("builds Desktop and Cloud WordPress external URLs with port & SSL fidelity", () => {
    expect(
      buildWpSiteUrl("mysite.test", { desktop: true, sslEnabled: true, activePort: 8080, sslPort: 8443 })
    ).toBe("https://mysite.test:8443");
    expect(
      buildWpSiteUrl("mysite.test", { desktop: true, sslEnabled: false, activePort: 8080, sslPort: 8443 })
    ).toBe("http://mysite.test:8080");
    expect(
      buildWpSiteUrl("example.com", { desktop: false, sslEnabled: true })
    ).toBe("https://example.com");
    expect(
      buildWpSiteUrl("example.com", { desktop: false, sslEnabled: false })
    ).toBe("http://example.com");
  });
});
