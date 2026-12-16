import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  subscribeNotificationStream,
  emitNotificationStreamEvent,
} from "../context/NotificationContext";
import {
  logger,
  getSessionCorrelationId,
  __resetLoggerStateForTests,
} from "../utils/logger";

describe("Singleton notification SSE & structured logger (Milestone 7.1)", () => {
  beforeEach(() => {
    __resetLoggerStateForTests();
    if (typeof (globalThis as any).window === "undefined") {
      (globalThis as any).window = globalThis;
    }
  });

  afterEach(() => {
    delete (globalThis as any).__DOCKPANEL__;
    delete (globalThis as any).__DOCKPANEL_TOKEN__;
    vi.restoreAllMocks();
  });

  it("fans out a single SSE notification event to multiple subscribers and isolates listener errors", () => {
    const receivedA: string[] = [];
    const receivedB: string[] = [];
    const unsubBad = subscribeNotificationStream(() => {
      throw new Error("boom in listener");
    });
    const unsubA = subscribeNotificationStream((ev) => {
      if (ev.id) receivedA.push(ev.id);
    });
    const unsubB = subscribeNotificationStream((ev) => {
      if (ev.id) receivedB.push(ev.id);
    });

    emitNotificationStreamEvent({ id: "evt-1", title: "Backup done" });
    unsubA();
    emitNotificationStreamEvent({ id: "evt-2", title: "SSL renewed" });
    unsubB();
    unsubBad();

    expect(receivedA).toEqual(["evt-1"]);
    expect(receivedB).toEqual(["evt-1", "evt-2"]);
  });

  it("forwards Desktop errors with stable correlation_id to POST /api/client-logs", () => {
    (globalThis as any).__DOCKPANEL__ = true;
    (globalThis as any).__DOCKPANEL_TOKEN__ = "secret-tok";
    const fetchMock = vi.fn().mockResolvedValue({ ok: true });
    vi.stubGlobal("fetch", fetchMock);

    const cid = getSessionCorrelationId();
    expect(getSessionCorrelationId()).toBe(cid);
    logger.error("Site creation failed:", new Error("port 80 busy"));

    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe("/api/client-logs");
    expect(init.method).toBe("POST");
    expect(init.headers["Authorization"]).toBe("Bearer secret-tok");
    const body = JSON.parse(init.body);
    expect(body.level).toBe("error");
    expect(body.correlation_id).toBe(cid);
    expect(body.message).toContain("Site creation failed:");
    expect(body.message).toContain("port 80 busy");
  });

  it("does not forward logs to /api/client-logs in Cloud browser mode", () => {
    delete (globalThis as any).__DOCKPANEL__;
    const fetchMock = vi.fn().mockResolvedValue({ ok: true });
    vi.stubGlobal("fetch", fetchMock);

    logger.error("Cloud warning only");
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
