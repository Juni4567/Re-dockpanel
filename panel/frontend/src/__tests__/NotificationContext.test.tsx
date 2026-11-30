import { describe, it, expect, beforeEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import { ApiError } from "../api";
import {
  NotificationProvider,
  GlobalNotificationBanner,
  NotificationCard,
  coalesceNotificationList,
  buildAlertDetails,
  defaultAutoDismissMs,
} from "../context/NotificationContext";
import ConfirmDialog from "../components/ConfirmDialog";

describe("NotificationContext & Real-Time Alerts", () => {
  beforeEach(() => {
    if (typeof (globalThis as any).window === "undefined") {
      (globalThis as any).window = globalThis;
    }
  });

  it("extracts rich HTTP diagnostic metadata from ApiError via buildAlertDetails", () => {
    const err = new ApiError(
      422,
      "SQL import failed on line 18",
      "invalid_sql",
      { error: "SQL import failed on line 18", hint: "Check charset" },
      "POST",
      "/databases/db-1/import",
      184,
      "2026-11-27T09:00:00.000Z"
    );

    const parsed = buildAlertDetails(err, {
      context: "Restore dump",
      category: "database",
      target: "wp_shop",
    });

    expect(parsed.message).toBe("SQL import failed on line 18");
    expect(parsed.meta.statusCode).toBe(422);
    expect(parsed.meta.method).toBe("POST");
    expect(parsed.meta.endpoint).toBe("/databases/db-1/import");
    expect(parsed.meta.durationMs).toBe(184);
    expect(parsed.meta.code).toBe("invalid_sql");
    expect(parsed.meta.target).toBe("wp_shop");
    expect(parsed.details).toContain("Operation: Restore dump");
    expect(parsed.details).toContain("POST /api/databases/db-1/import (184ms)");
    expect(parsed.details).toContain("HTTP Code: 422 [invalid_sql]");
    expect(parsed.details).toContain("Check charset");
  });

  it("extracts stack summary from generic Error instances", () => {
    const err = new Error("Connection refused");
    const parsed = buildAlertDetails(err, {
      context: "Connect live sync",
      target: "shop.test",
    });

    expect(parsed.message).toBe("Connection refused");
    expect(parsed.meta.target).toBe("shop.test");
    expect(parsed.details).toContain("Operation: Connect live sync");
    expect(parsed.details).toContain("Target:    shop.test");
    expect(parsed.details).toContain("Error:     Error: Connection refused");
  });

  it("computes severity-aware auto-dismiss durations and respects overrides", () => {
    expect(defaultAutoDismissMs("error")).toBe(0);
    expect(defaultAutoDismissMs("warn")).toBe(12000);
    expect(defaultAutoDismissMs("success")).toBe(8000);
    expect(defaultAutoDismissMs("info")).toBe(8000);
    expect(defaultAutoDismissMs("success", { autoDismissMs: 5000 })).toBe(5000);
    expect(defaultAutoDismissMs("error", { autoDismissMs: 4000 })).toBe(4000);
  });

  it("renders NotificationProvider with empty GlobalNotificationBanner cleanly", () => {
    const html = renderToString(
      React.createElement(
        NotificationProvider,
        null,
        React.createElement(GlobalNotificationBanner, null)
      )
    );
    expect(html).toBe("");
  });

  it("renders ConfirmDialog with keep-files checkbox option", () => {
    const html = renderToString(
      React.createElement(ConfirmDialog, {
        title: 'Remove "shop.local"?',
        label: "Confirm removal",
        checkbox: {
          label: "Delete website folder and files from disk",
          description: "Uncheck to keep files.",
          checked: false,
          onChange: () => {},
        },
        onConfirm: () => {},
        onCancel: () => {},
      })
    );
    expect(html).toContain("Delete website folder and files from disk");
    expect(html).toContain("Uncheck to keep files.");
  });

  it("renders NotificationCard minimized by default until expanded", () => {
    const now = Date.now();
    const html = renderToString(
      React.createElement(NotificationCard, {
        item: {
          id: "notif-min-1",
          type: "success",
          title: "WordPress Plugin Action",
          message: "Disabled plugin 'autoptimize/autoptimize.php' directly in database",
          details: "Plugin: autoptimize/autoptimize.php\nDatabase updated cleanly",
          logs: [
            "[07:23:18] Action: deactivate",
            "[07:23:18] Disabled plugin 'autoptimize/autoptimize.php' directly in database",
          ],
          meta: {
            source: "live-sse",
            live: true,
            confirmedByServer: true,
            category: "site",
            target: "redesignonlinevignettelocal.local",
            timestamp: new Date(now).toISOString(),
          },
          createdAt: now,
          updatedAt: now,
          autoDismissMs: 8000,
        },
        nowMs: now,
        onDismiss: () => {},
        onTogglePin: () => {},
      })
    );

    expect(html).toContain("WordPress Plugin Action");
    expect(html).toContain("Verified");
    expect(html).toContain("Expand Details (2 logs)");
    // Minimized at first: inline log strip, Copy Log button, and preformatted details stay collapsed until clicked
    expect(html).not.toContain("[07:23:18] Action: deactivate");
    expect(html).not.toContain("Copy Log");
    expect(html).not.toContain("Database updated cleanly");
  });

  it("coalesces matching action and live-sse notifications into a single Verified card across distinct actions", () => {
    const t0 = 1_700_000_000_000;
    // 1. Frontend action notification (plugin A)
    let list = coalesceNotificationList([], {
      type: "success",
      title: "WordPress Plugin Action",
      message: "Disabled plugin 'autoptimize/autoptimize.php' directly in database",
      details: "Action: deactivate",
      meta: {
        source: "action",
        category: "site",
        target: "redesignonlinevignettelocal.local",
        dedupeKey: "wp-plugin:redesignonlinevignettelocal.local:autoptimize/autoptimize.php",
      },
      now: t0,
    });
    expect(list).toHaveLength(1);

    // 2. Concurrent action notification on SAME site for a DIFFERENT plugin (plugin B) -> must NOT overwrite plugin A
    list = coalesceNotificationList(list, {
      type: "success",
      title: "WordPress Plugin Action",
      message: "Activated plugin 'hello.php' directly in database",
      details: "Action: activate",
      meta: {
        source: "action",
        category: "site",
        target: "redesignonlinevignettelocal.local",
        dedupeKey: "wp-plugin:redesignonlinevignettelocal.local:hello.php",
      },
      now: t0 + 100,
    });
    expect(list).toHaveLength(2);

    // 3. Backend SSE confirmation arrives with eventId UUID and no matching semantic dedupeKey
    list = coalesceNotificationList(list, {
      type: "success",
      title: "WordPress Plugin Action",
      message: "Plugin autoptimize/autoptimize.php -> deactivate on redesignonlinevignettelocal.local",
      details: "Event: wp_plugin | Target: site (redesignonlinevignettelocal.local)",
      meta: {
        source: "live-sse",
        live: true,
        eventId: "evt-uuid-999",
        category: "site",
        target: "redesignonlinevignettelocal.local",
        code: "wp_plugin",
      },
      now: t0 + 250,
    });

    // Must update the existing autoptimize card with Verified tag instead of adding a 3rd card!
    expect(list).toHaveLength(2);
    const autoptimizeCard = list.find((n) => n.message.includes("autoptimize/autoptimize.php"));
    expect(autoptimizeCard).toBeDefined();
    expect(autoptimizeCard!.meta?.live).toBe(true);
    expect(autoptimizeCard!.meta?.confirmedByServer).toBe(true);
  });
});
