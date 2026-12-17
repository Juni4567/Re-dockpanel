import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { api, clearApiCache, withDesktopToken, getDesktopAuthHeaders } from "../api";

if (typeof (globalThis as unknown as { window?: unknown }).window === "undefined") {
  (globalThis as unknown as { window: unknown }).window = globalThis;
}

function mockJsonResponse(data: unknown, ok = true, status = 200) {
  return {
    ok,
    status,
    json: async () => data,
  };
}

function createLocalStorageMock(initial: Record<string, string> = {}) {
  const store = new Map<string, string>(Object.entries(initial));
  return {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => {
      store.set(key, value);
    },
    removeItem: (key: string) => {
      store.delete(key);
    },
    clear: () => {
      store.clear();
    },
  };
}

describe("Desktop Auth Token Helpers", () => {
  const win = window as unknown as { __DOCKPANEL_TOKEN__?: string };

  afterEach(() => {
    delete win.__DOCKPANEL_TOKEN__;
  });

  it("appends ?token= or &token= to EventSource URLs when __DOCKPANEL_TOKEN__ is set", () => {
    expect(withDesktopToken("/api/sites/1/provision-log")).toBe("/api/sites/1/provision-log");

    win.__DOCKPANEL_TOKEN__ = "secret-abc";
    expect(withDesktopToken("/api/sites/1/provision-log")).toBe(
      "/api/sites/1/provision-log?token=secret-abc",
    );
    expect(withDesktopToken("/api/sites/1/logs/stream?type=access&lines=200")).toBe(
      "/api/sites/1/logs/stream?type=access&lines=200&token=secret-abc",
    );
    expect(getDesktopAuthHeaders()).toEqual({ Authorization: "Bearer secret-abc" });
  });
});

describe("api GET dedup, TTL cache & mutation invalidation", () => {
  beforeEach(() => {
    clearApiCache();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  afterEach(() => {
    clearApiCache();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("deduplicates concurrent api.get('/sites') calls into a single fetch", async () => {
    let resolveFetch!: (value: ReturnType<typeof mockJsonResponse>) => void;
    const fetchMock = vi.fn(
      () =>
        new Promise<ReturnType<typeof mockJsonResponse>>((resolve) => {
          resolveFetch = resolve;
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    const p1 = api.get<Array<{ id: string }>>("/sites");
    const p2 = api.get<Array<{ id: string }>>("/sites");
    expect(fetchMock).toHaveBeenCalledTimes(1);

    resolveFetch(mockJsonResponse([{ id: "s1" }]));
    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1).toEqual([{ id: "s1" }]);
    expect(r2).toEqual([{ id: "s1" }]);
  });

  it("rejects only the aborted caller without aborting a shared in-flight GET", async () => {
    let resolveFetch!: (value: ReturnType<typeof mockJsonResponse>) => void;
    const fetchMock = vi.fn(
      () =>
        new Promise<ReturnType<typeof mockJsonResponse>>((resolve) => {
          resolveFetch = resolve;
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    const ac = new AbortController();
    const abortedCall = api.get<Array<{ id: string }>>("/sites", { signal: ac.signal });
    const liveCall = api.get<Array<{ id: string }>>("/sites");
    expect(fetchMock).toHaveBeenCalledTimes(1);

    ac.abort();
    await expect(abortedCall).rejects.toMatchObject({ name: "AbortError" });

    resolveFetch(mockJsonResponse([{ id: "s1" }]));
    await expect(liveCall).resolves.toEqual([{ id: "s1" }]);
  });

  it("serves cached GET responses within 15s, expires after 15s, and keys separately by dp-active-server", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
    const ls = createLocalStorageMock();
    vi.stubGlobal("localStorage", ls);

    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(mockJsonResponse([{ id: "local-1" }]))
      .mockResolvedValueOnce(mockJsonResponse([{ id: "srv-2-data" }]))
      .mockResolvedValueOnce(mockJsonResponse([{ id: "local-2" }]));
    vi.stubGlobal("fetch", fetchMock);

    expect(await api.get("/sites")).toEqual([{ id: "local-1" }]);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    vi.advanceTimersByTime(14_000);
    expect(await api.get("/sites")).toEqual([{ id: "local-1" }]);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    ls.setItem("dp-active-server", "srv-2");
    expect(await api.get("/sites")).toEqual([{ id: "srv-2-data" }]);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const [, secondInit] = fetchMock.mock.calls[1] as [string, RequestInit];
    expect(secondInit.headers).toMatchObject({ "X-Server-Id": "srv-2" });

    ls.removeItem("dp-active-server");
    vi.advanceTimersByTime(2_000);
    expect(await api.get("/sites")).toEqual([{ id: "local-2" }]);
    expect(fetchMock).toHaveBeenCalledTimes(3);
  });

  it("bypasses cache on no-store, skipCache, ?refresh=1, /auth/*, /health, and rejected fetches", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(mockJsonResponse({ step: 1 }))
      .mockResolvedValueOnce(mockJsonResponse({ step: 2 }))
      .mockResolvedValueOnce(mockJsonResponse({ step: 3 }))
      .mockResolvedValueOnce(mockJsonResponse({ step: 4 }))
      .mockResolvedValueOnce(mockJsonResponse({ step: 5 }))
      .mockResolvedValueOnce(mockJsonResponse({ enabled: true }))
      .mockResolvedValueOnce(mockJsonResponse({ enabled: false }))
      .mockResolvedValueOnce(mockJsonResponse({ active_port: 80 }))
      .mockResolvedValueOnce(mockJsonResponse({ active_port: 8080 }))
      .mockResolvedValueOnce(mockJsonResponse({ error: "Server error" }, false, 500))
      .mockResolvedValueOnce(mockJsonResponse({ ok: true }));
    vi.stubGlobal("fetch", fetchMock);

    // Populate cache first, then bypass via no-store & skipCache
    await api.get("/sites");
    await api.get("/sites", { cache: "no-store" });
    await api.get("/sites", { skipCache: true });

    await api.get("/sites?refresh=1");
    await api.get("/sites?refresh=1");

    await api.get("/auth/2fa/status");
    await api.get("/auth/2fa/status");

    await api.get("/health");
    await api.get("/health");

    await expect(api.get("/sites/err")).rejects.toThrow("Server error");
    expect(await api.get("/sites/err")).toEqual({ ok: true });
    expect(fetchMock).toHaveBeenCalledTimes(11);
  });

  it("invalidates /sites and /sites/123 cache entries on plugin install POST while preserving other sites", async () => {
    const fetchMock = vi.fn().mockImplementation(async (url: string) => {
      return mockJsonResponse({ url });
    });
    vi.stubGlobal("fetch", fetchMock);

    await api.get("/sites");
    await api.get("/sites/123");
    await api.get("/sites/123/wordpress");
    await api.get("/wordpress/sites");
    await api.get("/sites/456");
    expect(fetchMock).toHaveBeenCalledTimes(5);

    // Confirm all 5 are cached before mutation
    await api.get("/sites");
    await api.get("/sites/123");
    await api.get("/sites/123/wordpress");
    await api.get("/wordpress/sites");
    await api.get("/sites/456");
    expect(fetchMock).toHaveBeenCalledTimes(5);

    await api.post("/sites/123/wordpress/plugins/install", { name: "akismet" });
    expect(fetchMock).toHaveBeenCalledTimes(6);

    // Unrelated site cache survives
    await api.get("/sites/456");
    expect(fetchMock).toHaveBeenCalledTimes(6);

    // Mutated site, list, and WP caches are invalidated
    await api.get("/sites");
    await api.get("/sites/123");
    await api.get("/sites/123/wordpress");
    await api.get("/wordpress/sites");
    expect(fetchMock).toHaveBeenCalledTimes(10);
  });

  it("clearApiCache() clears cached entries and prevents pre-clear in-flight GETs from populating cache", async () => {
    let resolveInFlight!: (value: ReturnType<typeof mockJsonResponse>) => void;
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(mockJsonResponse([{ id: "user-a-cached" }]))
      .mockImplementationOnce(
        () =>
          new Promise<ReturnType<typeof mockJsonResponse>>((resolve) => {
            resolveInFlight = resolve;
          }),
      )
      .mockResolvedValueOnce(mockJsonResponse([{ id: "user-b-cached" }]))
      .mockResolvedValueOnce(mockJsonResponse([{ id: "user-b-fresh" }]));
    vi.stubGlobal("fetch", fetchMock);

    // 1. Populate cached entry for User A, then start an in-flight GET on another endpoint
    expect(await api.get("/sites")).toEqual([{ id: "user-a-cached" }]);
    const staleInFlight = api.get("/databases");
    expect(fetchMock).toHaveBeenCalledTimes(2);

    // 2. User switches / logs out -> clearApiCache()
    clearApiCache();

    // Cached entry is gone immediately
    expect(await api.get("/sites")).toEqual([{ id: "user-b-cached" }]);
    expect(fetchMock).toHaveBeenCalledTimes(3);

    // 3. Stale pre-clear in-flight GET resolves later; its caller still resolves,
    //    but it MUST NOT populate getCache for the subsequent session.
    resolveInFlight(mockJsonResponse([{ id: "user-a-stale" }]));
    expect(await staleInFlight).toEqual([{ id: "user-a-stale" }]);

    expect(await api.get("/databases")).toEqual([{ id: "user-b-fresh" }]);
    expect(fetchMock).toHaveBeenCalledTimes(4);
  });

  it("invalidates /monitors, /backups, /ssl, /status-page, /dns, /mail, and /desktop/mail caches on PUT /sites/:id/domain", async () => {
    const fetchMock = vi.fn().mockImplementation(async (url: string) => {
      return mockJsonResponse({ url });
    });
    vi.stubGlobal("fetch", fetchMock);

    const endpoints = [
      "/sites",
      "/sites/123",
      "/sites/456",
      "/monitors",
      "/backups",
      "/ssl/certificates",
      "/status-page",
      "/dns/zones",
      "/mail/domains",
      "/desktop/mail/messages",
    ];
    for (const ep of endpoints) {
      await api.get(ep);
    }
    expect(fetchMock).toHaveBeenCalledTimes(endpoints.length);

    // Confirm all entries are cached before mutation
    for (const ep of endpoints) {
      await api.get(ep);
    }
    expect(fetchMock).toHaveBeenCalledTimes(endpoints.length);

    await api.put("/sites/123/domain", { new_domain: "new-domain.test" });
    expect(fetchMock).toHaveBeenCalledTimes(endpoints.length + 1);

    // Unrelated site cache survives
    await api.get("/sites/456");
    expect(fetchMock).toHaveBeenCalledTimes(endpoints.length + 1);

    // Site and cross-module domain caches are invalidated
    const invalidated = [
      "/sites",
      "/sites/123",
      "/monitors",
      "/backups",
      "/ssl/certificates",
      "/status-page",
      "/dns/zones",
      "/mail/domains",
      "/desktop/mail/messages",
    ];
    for (const ep of invalidated) {
      await api.get(ep);
    }
    expect(fetchMock).toHaveBeenCalledTimes(endpoints.length + 1 + invalidated.length);
  });

  it("clears GET cache on 401 session_invalid responses", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(mockJsonResponse([{ id: "user-a" }]))
      .mockResolvedValueOnce(mockJsonResponse({ error: "Expired", code: "session_invalid" }, false, 401))
      .mockResolvedValueOnce(mockJsonResponse([{ id: "user-b" }]));
    vi.stubGlobal("fetch", fetchMock);

    expect(await api.get("/sites")).toEqual([{ id: "user-a" }]);
    await expect(api.post("/sites/1/restart")).rejects.toMatchObject({ status: 401, code: "session_invalid" });

    // Next GET must hit network rather than returning pre-invalidation cached data
    expect(await api.get("/sites")).toEqual([{ id: "user-b" }]);
    expect(fetchMock).toHaveBeenCalledTimes(3);
  });
});
