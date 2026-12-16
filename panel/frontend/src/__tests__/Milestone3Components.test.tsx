import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import DesktopRedisCard, {
  startLocalRedis,
  stopLocalRedis,
  flushLocalRedis,
} from "../components/DesktopRedisCard";
import SiteProcessesPanel, {
  addSiteProcess,
  startSiteProcess,
  stopSiteProcess,
} from "../components/SiteProcessesPanel";
import SiteLocalCronPanel, {
  runSiteLocalCron,
  toggleSiteLocalCron,
} from "../components/SiteLocalCronPanel";

const { postMock, putMock } = vi.hoisted(() => ({
  postMock: vi.fn(),
  putMock: vi.fn(),
}));

vi.mock("../api", () => ({
  api: {
    get: vi.fn(),
    post: postMock,
    put: putMock,
    delete: vi.fn(),
  },
}));

describe("Milestone 3 Desktop Components (Redis, Processes, Local Cron)", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    postMock.mockResolvedValue({ ok: true });
    putMock.mockResolvedValue({ ok: true });
  });

  it("renders DesktopRedisCard for stopped and running states and invokes Redis endpoints", async () => {
    const stoppedHtml = renderToStaticMarkup(
      React.createElement(DesktopRedisCard, {
        initialStatus: {
          installed: false,
          running: false,
          host: "127.0.0.1",
          port: null,
          binary_path: null,
          memory_used_human: null,
          keys_count: null,
          maxmemory_mb: 128,
        },
      })
    );
    expect(stoppedHtml).toContain("Install &amp; Start Redis");
    expect(stoppedHtml).toContain("NOT INSTALLED");

    const runningHtml = renderToStaticMarkup(
      React.createElement(DesktopRedisCard, {
        initialStatus: {
          installed: true,
          running: true,
          host: "127.0.0.1",
          port: 6379,
          binary_path: "redis-server.exe",
          memory_used_human: "1.40M",
          keys_count: 19,
          maxmemory_mb: 128,
        },
      })
    );
    expect(runningHtml).toContain("RUNNING :6379");
    expect(runningHtml).toContain("1.40M");
    expect(runningHtml).toContain("Flush All Keys");

    await startLocalRedis();
    expect(postMock).toHaveBeenCalledWith("/desktop/redis/start", {});
    await flushLocalRedis();
    expect(postMock).toHaveBeenCalledWith("/desktop/redis/flush", {});
    await stopLocalRedis();
    expect(postMock).toHaveBeenCalledWith("/desktop/redis/stop", {});
  });

  it("renders SiteProcessesPanel presets & running workers and invokes process lifecycle API", async () => {
    const html = renderToStaticMarkup(
      React.createElement(SiteProcessesPanel, {
        siteId: "s-lar",
        initialPresets: [
          { name: "Laravel Queue Worker", command: "php artisan queue:work --tries=3" },
        ],
        initialProcesses: [
          {
            id: "p1",
            name: "Vite Dev Server",
            command: "npm run dev",
            cwd_rel: "",
            auto_start: false,
            restart_on_crash: true,
            status: "running",
            pid: 5120,
            started_at: "2026-12-16T00:00:00Z",
          },
        ],
      })
    );
    expect(html).toContain("+ Laravel Queue Worker");
    expect(html).toContain("Vite Dev Server");
    expect(html).toContain("PID 5120");

    await addSiteProcess("s-lar", "Queue", "php artisan queue:work", true);
    expect(postMock).toHaveBeenCalledWith("/sites/s-lar/processes", {
      name: "Queue",
      command: "php artisan queue:work",
      start_now: true,
    });
    await startSiteProcess("s-lar", "p1");
    expect(postMock).toHaveBeenCalledWith("/sites/s-lar/processes/p1/start", {});
    await stopSiteProcess("s-lar", "p1");
    expect(postMock).toHaveBeenCalledWith("/sites/s-lar/processes/p1/stop", {});
  });

  it("renders SiteLocalCronPanel overdue WP hooks and invokes cron run & toggle API", async () => {
    const html = renderToStaticMarkup(
      React.createElement(SiteLocalCronPanel, {
        siteId: "s-wp",
        initialData: {
          kind: "wordpress",
          enabled: true,
          overdue_count: 2,
          jobs: [
            {
              hook: "wc_cleanup_sessions",
              next_run_ts: 1700000000,
              next_run_iso: "2023-11-14T22:13:20Z",
              overdue: true,
              schedule: "hourly",
              source: "wp-cron",
            },
          ],
        },
      })
    );
    expect(html).toContain("WP-Cron Inspector");
    expect(html).toContain("2 overdue");
    expect(html).toContain("wc_cleanup_sessions");
    expect(html).toContain("Run Now");

    await runSiteLocalCron("s-wp", "wc_cleanup_sessions");
    expect(postMock).toHaveBeenCalledWith("/sites/s-wp/crons/local/run", {
      hook: "wc_cleanup_sessions",
    });
    await toggleSiteLocalCron("s-wp", true);
    expect(putMock).toHaveBeenCalledWith("/sites/s-wp/crons/local/toggle", { enabled: true });
  });
});
