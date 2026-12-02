import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import CloneSiteModal, { deriveTargetDbPreview } from "../components/CloneSiteModal";

vi.mock("../utils/desktop", () => ({
  isDesktopApp: () => true,
}));

vi.mock("../api", () => ({
  api: {
    get: vi.fn().mockResolvedValue(null),
    post: vi.fn().mockResolvedValue({ domain: "clone-shop.local" }),
  },
}));

describe("CloneSiteModal", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("derives valid 64-char-safe MariaDB database name previews", () => {
    expect(deriveTargetDbPreview("clone-shop.local")).toBe("clone_shop_local_wp");
    const veryLong = deriveTargetDbPreview(
      "very-long-staging-subdomain.with-lots-of-labels.example-store.local"
    );
    expect(veryLong.length).toBeLessThanOrEqual(56);
    expect(veryLong.endsWith("_wp")).toBe(true);
  });

  it("renders DB isolation modes, URL rewrite, and cache skip controls when open", () => {
    const html = renderToString(
      React.createElement(CloneSiteModal, {
        isOpen: true,
        onClose: vi.fn(),
        siteId: "site-1",
        domain: "shop.local",
        onCloned: vi.fn(),
      })
    );
    expect(html).toContain("Clone Website");
    expect(html).toContain("Clone &amp; Isolate Database");
    expect(html).toContain("Fresh Empty Database");
    expect(html).toContain("Files Only");
    expect(html).toContain("Rewrite domain &amp; URLs across database and config");
    expect(html).toContain("Skip cache, log &amp; temporary bloat during file copy");
    expect(html).toContain("Create Independent Clone");
  });
});
