import { describe, it, expect, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { Breadcrumbs, SiteSubNav } from "../components/Breadcrumbs";

describe("Breadcrumbs & SiteSubNav", () => {
  it("renders accessible breadcrumb landmark and aria-current on last item", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <Breadcrumbs
          items={[
            { label: "Sites", to: "/sites" },
            { label: "example.com", to: "/sites/123", mono: true },
            { label: "WordPress" },
          ]}
        />
      </MemoryRouter>,
    );
    expect(html).toContain('aria-label="Breadcrumb"');
    expect(html).toContain('href="/sites"');
    expect(html).toContain('href="/sites/123"');
    expect(html).toContain('aria-current="page"');
    expect(html).toContain("WordPress");
  });

  it("renders WordPress tab inside SiteSubNav when isWordPress is true", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/sites/123"]}>
        <SiteSubNav siteId="123" isWordPress activeSection="wordpress" onSelectTab={vi.fn()} />
      </MemoryRouter>,
    );
    expect(html).toContain('aria-label="Site modules"');
    expect(html).toContain("WordPress");
    expect(html).toContain('href="/sites/123/files"');
    expect(html).toContain('href="/sites/123/backups"');
  });

  it("omits WordPress tab when isWordPress is false", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/sites/123"]}>
        <SiteSubNav siteId="123" isWordPress={false} activeSection="overview" />
      </MemoryRouter>,
    );
    expect(html).not.toContain("WordPress");
  });
});
