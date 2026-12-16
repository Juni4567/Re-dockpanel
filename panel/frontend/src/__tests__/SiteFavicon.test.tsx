import { describe, it, expect } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import SiteFavicon, { isLocalOrNonPublicHost } from "../components/SiteFavicon";

describe("SiteFavicon local short-circuit", () => {
  it("classifies local, dev, single-label, and IP hosts as non-public", () => {
    expect(isLocalOrNonPublicHost("demo.test")).toBe(true);
    expect(isLocalOrNonPublicHost("shop.local")).toBe(true);
    expect(isLocalOrNonPublicHost("localhost")).toBe(true);
    expect(isLocalOrNonPublicHost("app.internal")).toBe(true);
    expect(isLocalOrNonPublicHost("127.0.0.1")).toBe(true);
    expect(isLocalOrNonPublicHost("192.168.1.50:8080")).toBe(true);
    expect(isLocalOrNonPublicHost("intranet")).toBe(true);
    expect(isLocalOrNonPublicHost("example.com")).toBe(false);
    expect(isLocalOrNonPublicHost("blog.dockpanel.dev")).toBe(false);
  });

  it("renders monogram immediately for .test/.local domains without external img tag", () => {
    const html = renderToStaticMarkup(<SiteFavicon domain="demo.test" />);
    expect(html).not.toContain("<img");
    expect(html).not.toContain("unavatar.io");
    expect(html).toContain(">D<");
  });

  it("renders external favicon img for public domains", () => {
    const html = renderToStaticMarkup(<SiteFavicon domain="example.com" />);
    expect(html).toContain("<img");
    expect(html).toContain("unavatar.io/example.com");
  });
});
