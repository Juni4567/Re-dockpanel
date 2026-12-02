import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import DesktopStorageCard, {
  cleanSelectedSafeCategories,
  DEFAULT_CACHE_SELECTION,
  type CacheKey,
} from "../components/DesktopStorageCard";

const { postMock } = vi.hoisted(() => ({
  postMock: vi.fn(),
}));

vi.mock("../api", () => ({
  api: {
    get: vi.fn(),
    post: postMock,
  },
}));

describe("DesktopStorageCard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    postMock.mockResolvedValue({ ok: true, cleared_bytes: 1024 * 1024 * 12 });
  });

  it("renders DB storage inside Default Websites Directory, auto-cleanup toggles, and cache breakdown", () => {
    const html = renderToString(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(DesktopStorageCard, {
          autoCleanupSafeFiles: true,
          autoCleanupDownloadCache: false,
          autoCleanupWebviewCache: false,
          onToggleSetting: vi.fn().mockResolvedValue(undefined),
          onMessage: vi.fn(),
          initialSummary: {
            default_sites_dir: "E:\\www-dockpanel",
            db_storage_dir: "E:\\www-dockpanel\\.dockpanel-db",
            mariadb_data_dir: "E:\\www-dockpanel\\.dockpanel-db\\mariadb-data",
            mariadb_bytes: 1024 * 1024 * 50,
            databases_dir: "E:\\www-dockpanel\\.dockpanel-db\\databases",
            sqlite_bytes: 1024 * 64,
            has_legacy_db_data: true,
            legacy_mariadb_dir: "C:\\Users\\dev\\DockPanel\\mariadb-data",
            legacy_mariadb_bytes: 1024 * 1024 * 100,
            legacy_databases_bytes: 0,
            total_reclaimable_bytes: 1024 * 1024 * 12,
            caches: {
              download_cache: { path: "C:\\cache", bytes: 1024 * 1024 * 10, file_count: 2 },
              temp_files: { path: "C:\\temp", bytes: 1024 * 1024, file_count: 3 },
              update_installers: { path: "C:\\updates", bytes: 0, file_count: 0 },
              thumbnails: { path: "C:\\thumbs", bytes: 1024 * 512, file_count: 4 },
              logs: { path: "C:\\logs", bytes: 1024 * 1024, reclaimable_bytes: 1024 * 512, file_count: 5 },
              webview_cache: { path: "C:\\wv", bytes: 1024 * 1024 * 2 },
            },
          },
        })
      )
    );

    expect(html).toContain("E:\\www-dockpanel\\.dockpanel-db");
    expect(html).toContain("Migrate Legacy DB Data");
    expect(html).toContain("Auto-delete safe temp files, old installers &amp; trim huge logs");
    expect(html).toContain("Auto-clean ZIP download cache (&gt;7d)");
    expect(html).toContain("Auto-clean WebView2 cache on startup");
    expect(html).toContain("Clean Selected Safe Files");
  });

  it("posts selected safe cache categories via cleanSelectedSafeCategories", async () => {
    const cats = (Object.keys(DEFAULT_CACHE_SELECTION) as CacheKey[]).filter(
      (k) => DEFAULT_CACHE_SELECTION[k]
    );
    const res = await cleanSelectedSafeCategories(cats);
    expect(postMock).toHaveBeenCalledWith("/desktop/clear-cache", {
      categories: [
        "download_cache",
        "temp_files",
        "update_installers",
        "thumbnails",
        "logs",
      ],
    });
    expect(res.cleared_bytes).toBe(1024 * 1024 * 12);
  });
});
