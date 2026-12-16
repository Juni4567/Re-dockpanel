import { describe, it, expect, vi, beforeEach } from "vitest";
import React from "react";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import DesktopStorageCard, {
  cleanSelectedSafeCategories,
  uninstallUnusedPhpVersion,
  DEFAULT_CACHE_SELECTION,
  type CacheKey,
} from "../components/DesktopStorageCard";

const { postMock, deleteMock, putMock } = vi.hoisted(() => ({
  postMock: vi.fn(),
  deleteMock: vi.fn(),
  putMock: vi.fn(),
}));

vi.mock("../api", () => ({
  api: {
    get: vi.fn(),
    post: postMock,
    put: putMock,
    delete: deleteMock,
  },
}));

describe("DesktopStorageCard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    postMock.mockResolvedValue({ ok: true, cleared_bytes: 1024 * 1024 * 12 });
    deleteMock.mockResolvedValue({ ok: true, version: "8.5", freed_bytes: 1024 * 1024 * 98 });
  });

  it("renders DB storage, smart backups, low-disk alert, installed PHP runtimes, and cache breakdown", () => {
    const html = renderToString(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(DesktopStorageCard, {
          autoCleanupSafeFiles: true,
          autoCleanupDownloadCache: true,
          autoCleanupWebviewCache: false,
          backupRetentionCount: 5,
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
            backups_dir: "E:\\www-dockpanel\\.dockpanel-backups",
            backups_bytes: 1024 * 1024 * 25,
            backup_retention_count: 5,
            system_drive_free_bytes: 1024 * 1024 * 1500,
            sites_drive_free_bytes: 1024 * 1024 * 1024 * 80,
            low_disk_space: true,
            runtimes: {
              php_bytes: 1024 * 1024 * 190,
              mariadb_bytes: 1024 * 1024 * 120,
              shims_bytes: 1024 * 1024 * 2,
              total_bytes: 1024 * 1024 * 312,
              php_versions: [
                {
                  version: "8.5",
                  path: "C:\\Users\\dev\\DockPanel\\bin\\php\\php8.5",
                  bytes: 1024 * 1024 * 98,
                  sites: [],
                  site_count: 0,
                  is_default: false,
                  removable: true,
                },
                {
                  version: "8.3",
                  path: "C:\\Users\\dev\\DockPanel\\bin\\php\\php8.3",
                  bytes: 1024 * 1024 * 92,
                  sites: ["shop.local"],
                  site_count: 1,
                  is_default: true,
                  removable: false,
                },
              ],
            },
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
    expect(html).toContain("E:\\www-dockpanel\\.dockpanel-backups");
    expect(html).toContain("Low disk space detected");
    expect(html).toContain("Installed PHP Runtimes");
    expect(html).toContain("PHP 8.5");
    expect(html).toContain("Unused");
    expect(html).toContain("Migrate Legacy DB Data");
    expect(html).toContain("Auto-delete safe temp files, old installers &amp; trim huge logs");
    expect(html).toContain("Auto-clean ZIP download cache (&gt;7d)");
    expect(html).toContain("Auto-clean WebView2 cache on startup");
    expect(html).toContain("Clean All Safe Files");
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

  it("calls DELETE /desktop/php-versions/{version} via uninstallUnusedPhpVersion", async () => {
    const res = await uninstallUnusedPhpVersion("8.5");
    expect(deleteMock).toHaveBeenCalledWith("/desktop/php-versions/8.5");
    expect(res.freed_bytes).toBe(1024 * 1024 * 98);
  });
});
