import { describe, it, expect, beforeEach, afterEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import DesktopMailCatcher, { nextUnreadCountAfterOpen } from "../components/DesktopMailCatcher";

if (typeof (globalThis as any).window === "undefined") {
  (globalThis as any).window = globalThis;
}

describe("DesktopMailCatcher Component", () => {
  const originalTauri = (window as any).__TAURI__;

  beforeEach(() => {
    (window as any).__TAURI__ = {};
  });

  afterEach(() => {
    if (originalTauri !== undefined) {
      (window as any).__TAURI__ = originalTauri;
    } else {
      delete (window as any).__TAURI__;
    }
  });

  it("renders local mail catcher header, test button, and inbox layout", () => {
    const html = renderToString(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/mail?domain=mysite.test"] },
        React.createElement(DesktopMailCatcher)
      )
    );

    expect(html).toContain("Local Mail Catcher");
    expect(html).toContain("Send Test Email");
    expect(html).toContain("Clear Inbox");
    expect(html).toContain("mysite.test");
    expect(html).toContain("All Mail");
    expect(html).toContain("Unread");
    expect(html).toContain("Attachments");
    expect(html).toContain("SMTP Config");
  });

  it("omits nested <main> tag and uses responsive xl:grid-cols-12 inbox layout with compact folder select", () => {
    const html = renderToString(
      React.createElement(
        MemoryRouter,
        { initialEntries: ["/mail?domain=mysite.test"] },
        React.createElement(DesktopMailCatcher)
      )
    );

    expect(html).not.toContain("<main");
    expect(html).toContain('aria-label="Email viewer"');
    expect(html).toContain("xl:grid-cols-12");
    expect(html).toContain('aria-label="Mailbox folder"');
  });

  it("computes nextUnreadCountAfterOpen accurately without clamping errors", () => {
    expect(nextUnreadCountAfterOpen(5, false)).toBe(4);
    expect(nextUnreadCountAfterOpen(0, false)).toBe(0);
    expect(nextUnreadCountAfterOpen(5, true)).toBe(5);
    expect(nextUnreadCountAfterOpen(0, true)).toBe(0);
  });
});
