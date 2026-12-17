import { describe, it, expect, beforeEach, afterEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import { MemoryRouter, Routes, Route } from "react-router-dom";
import { AuthProvider } from "../context/AuthContext";
import Backups from "../pages/Backups";

if (typeof (globalThis as any).window === "undefined") {
  (globalThis as any).window = globalThis;
}

describe("Backups Page (Desktop)", () => {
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

  it("renders Desktop Scheduled Backups card with Off/Daily/Weekly and Settings link without Cloud controls", () => {
    const html = renderToString(
      React.createElement(
        AuthProvider,
        null,
        React.createElement(
          MemoryRouter,
          { initialEntries: ["/sites/1/backups"] },
          React.createElement(
            Routes,
            null,
            React.createElement(Route, {
              path: "/sites/:id/backups",
              element: React.createElement(Backups),
            })
          )
        )
      )
    );

    expect(html).toContain("Scheduled Backups");
    expect(html).toContain("Off");
    expect(html).toContain("Daily");
    expect(html).toContain("Weekly");
    expect(html).toContain("Keep latest 5");
    expect(html).toContain("S3 Auto-Upload");
    expect(html).toContain("/settings?tab=general");
    expect(html).not.toContain(">Custom<");
    expect(html).not.toContain(">Destination<");
  });

  it("renders Cloud Scheduled Backup card when not running on Desktop", () => {
    delete (window as any).__TAURI__;
    const html = renderToString(
      React.createElement(
        AuthProvider,
        null,
        React.createElement(
          MemoryRouter,
          { initialEntries: ["/sites/1/backups"] },
          React.createElement(
            Routes,
            null,
            React.createElement(Route, {
              path: "/sites/:id/backups",
              element: React.createElement(Backups),
            })
          )
        )
      )
    );

    expect(html).toContain("Scheduled Backup");
    expect(html).toContain("Set Up");
    expect(html).not.toContain("Scheduled Backups");
    expect(html).not.toContain("S3 Auto-Upload");
  });
});
