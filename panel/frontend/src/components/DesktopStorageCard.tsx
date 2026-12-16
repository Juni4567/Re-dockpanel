import { useState, useEffect, useCallback } from "react";
import { Link } from "react-router-dom";
import { api } from "../api";
import { formatSize } from "../utils/format";

export interface PhpRuntimeUsage {
  version: string;
  path: string;
  bytes: number;
  sites: string[];
  site_count: number;
  is_default: boolean;
  removable: boolean;
}

export interface StorageSummaryResponse {
  default_sites_dir: string;
  db_storage_dir: string;
  mariadb_data_dir: string;
  mariadb_bytes: number;
  databases_dir: string;
  sqlite_bytes: number;
  legacy_mariadb_dir?: string;
  legacy_mariadb_bytes?: number;
  legacy_databases_dir?: string;
  legacy_databases_bytes?: number;
  has_legacy_db_data?: boolean;
  backups_dir?: string;
  backups_bytes?: number;
  legacy_backups_dir?: string;
  legacy_backups_bytes?: number;
  backup_retention_count?: number;
  mail_inbox_bytes?: number;
  system_drive_free_bytes?: number | null;
  sites_drive_free_bytes?: number | null;
  low_disk_space?: boolean;
  runtimes?: {
    php_bytes: number;
    mariadb_bytes: number;
    shims_bytes: number;
    total_bytes: number;
    php_versions: PhpRuntimeUsage[];
  };
  total_reclaimable_bytes: number;
  caches: {
    download_cache: { path: string; bytes: number; file_count: number };
    temp_files: { path: string; bytes: number; file_count: number };
    update_installers: { path: string; bytes: number; file_count: number };
    thumbnails: { path: string; bytes: number; file_count: number };
    logs: { path: string; bytes: number; reclaimable_bytes: number; file_count: number };
    webview_cache: { path: string; bytes: number };
  };
}

interface DesktopStorageCardProps {
  autoCleanupSafeFiles: boolean;
  autoCleanupDownloadCache: boolean;
  autoCleanupWebviewCache: boolean;
  backupRetentionCount?: number;
  onToggleSetting: (key: string, next: boolean) => Promise<void>;
  onChangeBackupRetention?: (count: number) => Promise<void>;
  onMessage: (msg: { text: string; type: "success" | "error" | "" }) => void;
  refreshTrigger?: number;
  initialSummary?: StorageSummaryResponse;
}

export type CacheKey =
  | "download_cache"
  | "temp_files"
  | "update_installers"
  | "thumbnails"
  | "logs"
  | "webview_cache";

export const DEFAULT_CACHE_SELECTION: Record<CacheKey, boolean> = {
  download_cache: true,
  temp_files: true,
  update_installers: true,
  thumbnails: true,
  logs: true,
  webview_cache: false,
};

export async function cleanSelectedSafeCategories(
  categories: CacheKey[]
): Promise<{ cleared_bytes?: number }> {
  return api.post<{ cleared_bytes?: number }>("/desktop/clear-cache", {
    categories,
  });
}

export async function uninstallUnusedPhpVersion(
  version: string
): Promise<{ ok?: boolean; version?: string; freed_bytes?: number }> {
  return api.delete<{ ok?: boolean; version?: string; freed_bytes?: number }>(
    `/desktop/php-versions/${encodeURIComponent(version)}`
  );
}

const CACHE_ROWS: { key: CacheKey; label: string; hint: string }[] = [
  {
    key: "download_cache",
    label: "Download Cache",
    hint: "Cached WordPress & plugin archives in %LOCALAPPDATA%\\DockPanel\\cache (PHP & MariaDB ZIPs auto-delete after install)",
  },
  {
    key: "temp_files",
    label: "Temp Working Files",
    hint: "Stale DockPanel temporary SQL/PHP/sync files in %TEMP%",
  },
  {
    key: "update_installers",
    label: "Old Update Installers",
    hint: "Downloaded DockPanel Desktop setup executables",
  },
  {
    key: "thumbnails",
    label: "Cached Site Thumbnails",
    hint: "Saved favicons & site preview cards (refetched automatically)",
  },
  {
    key: "logs",
    label: "Orphan & Oversized Site Logs",
    hint: "Deletes orphan/legacy logs, trims logs over 5 MB to 256 KB, and caps total logs at 20 MB",
  },
  {
    key: "webview_cache",
    label: "WebView2 Browser Cache",
    hint: "Embedded browser HTTP, GPU/Dawn & Edge component caches (preserves login & app settings)",
  },
];

const RETENTION_OPTIONS = [
  { value: 3, label: "Keep last 3 backups / site" },
  { value: 5, label: "Keep last 5 backups / site (Recommended)" },
  { value: 10, label: "Keep last 10 backups / site" },
  { value: 0, label: "Unlimited (manual cleanup)" },
];

export default function DesktopStorageCard({
  autoCleanupSafeFiles,
  autoCleanupDownloadCache,
  autoCleanupWebviewCache,
  backupRetentionCount,
  onToggleSetting,
  onChangeBackupRetention,
  onMessage,
  refreshTrigger = 0,
  initialSummary,
}: DesktopStorageCardProps) {
  const [summary, setSummary] = useState<StorageSummaryResponse | null>(initialSummary ?? null);
  const [loading, setLoading] = useState(!initialSummary);
  const [cleaning, setCleaning] = useState(false);
  const [migrating, setMigrating] = useState(false);
  const [removingPhp, setRemovingPhp] = useState<string | null>(null);
  const [savingRetention, setSavingRetention] = useState(false);
  const [selected, setSelected] = useState<Record<CacheKey, boolean>>(DEFAULT_CACHE_SELECTION);

  const effectiveRetention =
    backupRetentionCount ?? summary?.backup_retention_count ?? 5;

  const loadSummary = useCallback(async () => {
    setLoading(true);
    try {
      const data = await api.get<StorageSummaryResponse>("/desktop/storage-summary");
      setSummary(data);
    } catch {
      // Non-fatal
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!initialSummary || refreshTrigger > 0) {
      loadSummary();
    }
  }, [loadSummary, refreshTrigger, initialSummary]);

  const handleCleanCategories = async (categories: CacheKey[]) => {
    if (categories.length === 0) {
      onMessage({ text: "Select at least one cache category to clean", type: "error" });
      return;
    }
    setCleaning(true);
    try {
      const res = await cleanSelectedSafeCategories(categories);
      const cleared = res?.cleared_bytes ?? 0;
      onMessage({
        text: `Reclaimed ${formatSize(cleared)} from safe cache & temporary files`,
        type: "success",
      });
      await loadSummary();
    } catch (e) {
      onMessage({
        text: e instanceof Error ? e.message : "Failed to clean safe files",
        type: "error",
      });
    } finally {
      setCleaning(false);
    }
  };

  const handleCleanSelected = async () => {
    const categories = (Object.keys(selected) as CacheKey[]).filter((k) => selected[k]);
    await handleCleanCategories(categories);
  };

  const handleCleanAllSafe = async () => {
    const allCats: CacheKey[] = [
      "download_cache",
      "temp_files",
      "update_installers",
      "thumbnails",
      "logs",
      "webview_cache",
    ];
    await handleCleanCategories(allCats);
  };

  const handleUninstallPhp = async (version: string) => {
    setRemovingPhp(version);
    try {
      const res = await uninstallUnusedPhpVersion(version);
      onMessage({
        text: `Removed unused PHP ${version} runtime (freed ${formatSize(res?.freed_bytes ?? 0)})`,
        type: "success",
      });
      await loadSummary();
    } catch (e) {
      onMessage({
        text: e instanceof Error ? e.message : `Failed removing PHP ${version}`,
        type: "error",
      });
    } finally {
      setRemovingPhp(null);
    }
  };

  const handleRetentionChange = async (nextCount: number) => {
    setSavingRetention(true);
    try {
      if (onChangeBackupRetention) {
        await onChangeBackupRetention(nextCount);
      } else {
        await api.put("/settings", { backup_retention_count: String(nextCount) });
        onMessage({ text: "Backup retention policy saved", type: "success" });
      }
      setSummary((prev) => (prev ? { ...prev, backup_retention_count: nextCount } : prev));
    } catch (e) {
      onMessage({
        text: e instanceof Error ? e.message : "Failed saving backup retention",
        type: "error",
      });
    } finally {
      setSavingRetention(false);
    }
  };

  const handleMigrateLegacy = async () => {
    setMigrating(true);
    try {
      const res = await api.post<{ migrated?: string[]; db_storage_dir?: string }>(
        "/desktop/migrate-db-storage",
        {}
      );
      const count = res?.migrated?.length ?? 0;
      onMessage({
        text:
          count > 0
            ? `Moved database storage into ${res?.db_storage_dir || "Default Websites Directory"}`
            : "No unmigrated legacy databases found (or destination already initialized)",
        type: "success",
      });
      await loadSummary();
    } catch (e) {
      onMessage({
        text: e instanceof Error ? e.message : "Failed migrating database storage",
        type: "error",
      });
    } finally {
      setMigrating(false);
    }
  };

  const getCategoryBytes = (key: CacheKey): number => {
    if (!summary) return 0;
    if (key === "logs") return summary.caches.logs.reclaimable_bytes ?? 0;
    return summary.caches[key]?.bytes ?? 0;
  };

  const selectedBytes = (Object.keys(selected) as CacheKey[])
    .filter((k) => selected[k])
    .reduce((acc, k) => acc + getCategoryBytes(k), 0);

  const totalDbBytes = (summary?.mariadb_bytes ?? 0) + (summary?.sqlite_bytes ?? 0);
  const totalRuntimeBytes = summary?.runtimes?.total_bytes ?? 0;
  const totalBackupsBytes =
    (summary?.backups_bytes ?? 0) + (summary?.legacy_backups_bytes ?? 0);
  const phpVersions = summary?.runtimes?.php_versions ?? [];
  const hasFreeBytes =
    typeof summary?.system_drive_free_bytes === "number" ||
    typeof summary?.sites_drive_free_bytes === "number";

  return (
    <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-hidden">
      <div className="px-5 py-3 border-b border-dark-600 flex items-center justify-between gap-2 flex-wrap">
        <div>
          <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest">
            Storage, Database Location &amp; Safe Auto-Cleanup
          </h3>
          <p className="text-xs text-dark-200 mt-0.5">
            Databases &amp; site backups stay inside your Default Websites Directory; caches &amp; WebView2 stay bounded automatically
          </p>
        </div>
        <button
          type="button"
          onClick={loadSummary}
          disabled={loading}
          className="px-2.5 py-1 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium disabled:opacity-50"
        >
          {loading ? "Scanning..." : "Refresh"}
        </button>
      </div>

      <div className="p-5 space-y-5">
        {/* Low Disk Space Warning Banner */}
        {summary?.low_disk_space && (
          <div className="border border-amber-500/50 bg-amber-500/10 rounded-lg p-3.5 flex items-center justify-between gap-3 flex-wrap">
            <div className="text-xs text-amber-200">
              <strong className="font-semibold text-amber-100">Low disk space detected (&lt; 2 GB free).</strong>{" "}
              Clean safe caches, remove unused PHP runtimes, or prune database bloat to prevent installs or backups from failing.
            </div>
            <button
              type="button"
              disabled={cleaning}
              onClick={handleCleanAllSafe}
              className="px-3 py-1.5 bg-amber-500/20 hover:bg-amber-500/30 border border-amber-500/40 text-amber-100 rounded text-xs font-medium shrink-0 disabled:opacity-50"
            >
              Clean All Safe Files
            </button>
          </div>
        )}

        {/* Storage Health Overview Tiles */}
        <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
          <div className="border border-dark-500 bg-dark-900/50 rounded-lg p-3">
            <div className="text-[11px] uppercase font-mono text-dark-400">Free Disk Space</div>
            <div className="text-sm font-mono text-dark-50 mt-1">
              {hasFreeBytes ? (
                <>
                  {typeof summary?.system_drive_free_bytes === "number" && (
                    <div>System: {formatSize(summary.system_drive_free_bytes)}</div>
                  )}
                  {typeof summary?.sites_drive_free_bytes === "number" &&
                    summary.sites_drive_free_bytes !== summary.system_drive_free_bytes && (
                      <div className="text-xs text-dark-300">
                        Sites drive: {formatSize(summary.sites_drive_free_bytes)}
                      </div>
                    )}
                </>
              ) : (
                "—"
              )}
            </div>
          </div>
          <div className="border border-dark-500 bg-dark-900/50 rounded-lg p-3">
            <div className="text-[11px] uppercase font-mono text-dark-400">Databases</div>
            <div className="text-sm font-mono text-dark-50 mt-1">{formatSize(totalDbBytes)}</div>
            <div className="text-[11px] text-dark-400 mt-0.5">MariaDB + SQLite</div>
          </div>
          <div className="border border-dark-500 bg-dark-900/50 rounded-lg p-3">
            <div className="text-[11px] uppercase font-mono text-dark-400">Runtimes</div>
            <div className="text-sm font-mono text-dark-50 mt-1">{formatSize(totalRuntimeBytes)}</div>
            <div className="text-[11px] text-dark-400 mt-0.5">
              PHP ({phpVersions.length}) · MariaDB · Shims
            </div>
          </div>
          <div className="border border-dark-500 bg-dark-900/50 rounded-lg p-3">
            <div className="text-[11px] uppercase font-mono text-dark-400">Backups &amp; Caches</div>
            <div className="text-sm font-mono text-dark-50 mt-1">
              {formatSize(totalBackupsBytes)} / {formatSize(summary?.total_reclaimable_bytes ?? 0)}
            </div>
            <div className="text-[11px] text-dark-400 mt-0.5">Backups · Reclaimable</div>
          </div>
        </div>

        {/* Unified Database & Backup Storage Info */}
        <div className="border border-dark-500 bg-dark-900/50 rounded-lg p-4 space-y-3">
          <div className="flex items-start justify-between gap-3 flex-wrap">
            <div className="min-w-0">
              <div className="text-sm font-medium text-dark-50">
                Database Storage Directory
              </div>
              <p className="text-xs font-mono text-rust-400 break-all mt-0.5">
                {summary?.db_storage_dir || "(uses Default Websites Directory)\\.dockpanel-db"}
              </p>
              <p className="text-[11px] text-dark-300 mt-1">
                MariaDB InnoDB tablespaces (<code>.ibd</code>):{" "}
                <span className="text-dark-100 font-mono">
                  {formatSize(summary?.mariadb_bytes ?? 0)}
                </span>{" "}
                &middot; SQLite DBs:{" "}
                <span className="text-dark-100 font-mono">
                  {formatSize(summary?.sqlite_bytes ?? 0)}
                </span>
              </p>
              <p className="text-[11px] text-dark-400 mt-1">
                Large <code>.ibd</code> files mirror imported WordPress table sizes and do not shrink automatically when rows are deleted. Use{" "}
                <Link to="/databases" className="text-rust-400 hover:underline">
                  Databases &rarr; Maintenance
                </Link>{" "}
                to prune bloat, run <code>OPTIMIZE TABLE</code>, or remove orphan databases.
              </p>
            </div>
            {summary?.has_legacy_db_data && (
              <button
                type="button"
                disabled={migrating}
                onClick={handleMigrateLegacy}
                className="px-3 py-1.5 bg-amber-500/20 hover:bg-amber-500/30 border border-amber-500/40 text-amber-300 rounded-lg text-xs font-medium disabled:opacity-50 shrink-0"
              >
                {migrating ? "Migrating..." : "Migrate Legacy DB Data"}
              </button>
            )}
          </div>
          {summary?.has_legacy_db_data && (
            <p className="text-[11px] text-amber-300/90 font-mono">
              Legacy data detected ({formatSize((summary.legacy_mariadb_bytes ?? 0) + (summary.legacy_databases_bytes ?? 0))}) at{" "}
              {summary.legacy_mariadb_dir}
            </p>
          )}

          {/* Smart Site Backups Location & Retention */}
          <div className="pt-3 border-t border-dark-700 flex items-center justify-between gap-3 flex-wrap">
            <div className="min-w-0">
              <div className="text-xs font-medium text-dark-100">
                Smart Site Backups ({formatSize(totalBackupsBytes)})
              </div>
              <p className="text-[11px] font-mono text-dark-300 break-all mt-0.5">
                {summary?.backups_dir || "(uses Default Websites Directory)\\.dockpanel-backups"}
              </p>
              <p className="text-[11px] text-dark-400 mt-0.5">
                Automatically excludes <code>node_modules/</code>, <code>vendor/</code>, <code>.git/</code>, caches &amp; logs.
              </p>
            </div>
            <label className="flex items-center gap-2 text-xs text-dark-200 shrink-0">
              <span>Retention:</span>
              <select
                aria-label="Backup retention policy"
                value={effectiveRetention}
                disabled={savingRetention}
                onChange={(e) => handleRetentionChange(Number(e.target.value))}
                className="bg-dark-800 border border-dark-500 rounded px-2.5 py-1 text-xs text-dark-100 focus:outline-none focus:border-rust-500"
              >
                {RETENTION_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
        </div>

        {/* Installed PHP Runtimes — Reclaim Space by Removing Unused Versions */}
        {phpVersions.length > 0 && (
          <div className="space-y-2.5">
            <div className="flex items-center justify-between gap-2 flex-wrap">
              <div className="text-xs font-medium text-dark-200 uppercase font-mono tracking-wider">
                Installed PHP Runtimes
              </div>
              <span className="text-xs font-mono text-dark-300">
                Total: {formatSize(summary?.runtimes?.php_bytes ?? 0)}
              </span>
            </div>
            <div className="divide-y divide-dark-700 border border-dark-500 rounded-lg bg-dark-900/40">
              {phpVersions.map((pv) => (
                <div
                  key={pv.version}
                  className="flex items-center justify-between gap-3 px-4 py-2.5 flex-wrap"
                >
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-xs font-mono font-medium text-dark-100">
                        PHP {pv.version}
                      </span>
                      {pv.is_default && (
                        <span className="px-1.5 py-0.5 rounded bg-rust-500/20 text-rust-300 text-[10px] font-mono">
                          Default
                        </span>
                      )}
                      {pv.site_count > 0 ? (
                        <span className="px-1.5 py-0.5 rounded bg-dark-700 text-dark-200 text-[10px] font-mono">
                          Used by {pv.site_count} {pv.site_count === 1 ? "site" : "sites"}
                        </span>
                      ) : !pv.is_default ? (
                        <span className="px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-300 text-[10px] font-mono">
                          Unused
                        </span>
                      ) : null}
                    </div>
                    <div className="text-[11px] text-dark-400 truncate mt-0.5">
                      {pv.sites.length > 0 ? pv.sites.join(", ") : pv.path}
                    </div>
                  </div>
                  <div className="flex items-center gap-3 shrink-0">
                    <span className="text-xs font-mono text-dark-200">
                      {formatSize(pv.bytes)}
                    </span>
                    <button
                      type="button"
                      disabled={!pv.removable || removingPhp === pv.version}
                      title={
                        pv.is_default
                          ? "Change Default PHP Version before removing"
                          : pv.site_count > 0
                          ? "Switch assigned sites to another PHP version first"
                          : `Remove unused PHP ${pv.version} runtime`
                      }
                      onClick={() => handleUninstallPhp(pv.version)}
                      className="px-2.5 py-1 rounded text-xs font-medium border border-dark-500 text-dark-200 hover:border-red-500/50 hover:text-red-300 hover:bg-red-500/10 disabled:opacity-40 disabled:cursor-not-allowed"
                    >
                      {removingPhp === pv.version ? "Removing..." : "Remove"}
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}

        {/* Auto-Cleanup Settings */}
        <div className="space-y-2.5">
          <div className="text-xs font-medium text-dark-200 uppercase font-mono tracking-wider">
            Automatic Safe Cleanup (On Startup &amp; Every 6 Hours)
          </div>
          <label className="border border-dark-500 bg-dark-900/50 p-3.5 rounded-lg flex items-center justify-between gap-3 cursor-pointer">
            <div>
              <div className="text-sm font-medium text-dark-50">
                Auto-delete safe temp files, old installers &amp; trim huge logs
              </div>
              <p className="text-[11px] text-dark-300 mt-0.5">
                Automatically removes stale DockPanel temp files (&gt;2h old), old update installers, orphan/legacy logs, and caps total logs at 20 MB. Never touches websites or databases.
              </p>
            </div>
            <input
              type="checkbox"
              aria-label="Auto-delete safe temp files, old installers and trim huge logs"
              checked={autoCleanupSafeFiles}
              onChange={(e) => onToggleSetting("auto_cleanup_safe_files", e.target.checked)}
              className="h-4 w-4 accent-rust-500 shrink-0"
            />
          </label>

          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label className="border border-dark-500 bg-dark-900/50 p-3.5 rounded-lg flex items-center justify-between gap-3 cursor-pointer">
              <div>
                <div className="text-sm font-medium text-dark-50">
                  Auto-clean ZIP download cache (&gt;7d)
                </div>
                <p className="text-[11px] text-dark-300 mt-0.5">
                  Removes cached WordPress archives older than 7 days (PHP &amp; MariaDB ZIPs auto-delete on extract)
                </p>
              </div>
              <input
                type="checkbox"
                aria-label="Auto-clean ZIP download cache older than 7 days"
                checked={autoCleanupDownloadCache}
                onChange={(e) => onToggleSetting("auto_cleanup_download_cache", e.target.checked)}
                className="h-4 w-4 accent-rust-500 shrink-0"
              />
            </label>

            <label className="border border-dark-500 bg-dark-900/50 p-3.5 rounded-lg flex items-center justify-between gap-3 cursor-pointer">
              <div>
                <div className="text-sm font-medium text-dark-50">
                  Auto-clean WebView2 cache on startup
                </div>
                <p className="text-[11px] text-dark-300 mt-0.5">
                  Clears embedded browser HTTP, GPU &amp; component caches before UI opens (capped at 32 MB)
                </p>
              </div>
              <input
                type="checkbox"
                aria-label="Auto-clean WebView2 cache on startup"
                checked={autoCleanupWebviewCache}
                onChange={(e) => onToggleSetting("auto_cleanup_webview_cache", e.target.checked)}
                className="h-4 w-4 accent-rust-500 shrink-0"
              />
            </label>
          </div>
        </div>

        {/* On-Demand Safe Cache Cleaner */}
        <div className="space-y-2.5">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <div className="text-xs font-medium text-dark-200 uppercase font-mono tracking-wider">
              Safe Cache &amp; Temporary Files
            </div>
            <span className="text-xs font-mono text-dark-300">
              Reclaimable: {formatSize(summary?.total_reclaimable_bytes ?? 0)}
            </span>
          </div>
          <div className="divide-y divide-dark-700 border border-dark-500 rounded-lg bg-dark-900/40">
            {CACHE_ROWS.map((row) => {
              const bytes = getCategoryBytes(row.key);
              return (
                <label
                  key={row.key}
                  className="flex items-center justify-between gap-3 px-4 py-2.5 cursor-pointer hover:bg-dark-800/40"
                >
                  <div className="flex items-center gap-3 min-w-0">
                    <input
                      type="checkbox"
                      checked={selected[row.key]}
                      onChange={(e) =>
                        setSelected((prev) => ({ ...prev, [row.key]: e.target.checked }))
                      }
                      className="h-4 w-4 accent-rust-500 shrink-0"
                    />
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-dark-100">{row.label}</div>
                      <div className="text-[11px] text-dark-400 truncate">{row.hint}</div>
                    </div>
                  </div>
                  <span className="text-xs font-mono text-dark-200 shrink-0">
                    {formatSize(bytes)}
                  </span>
                </label>
              );
            })}
          </div>
          <div className="flex items-center justify-end gap-3 pt-1 flex-wrap">
            <button
              type="button"
              disabled={cleaning}
              onClick={handleCleanAllSafe}
              className="px-3.5 py-2 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded-lg text-sm font-medium disabled:opacity-50"
            >
              Clean All Safe Files
            </button>
            <button
              type="button"
              disabled={cleaning}
              onClick={handleCleanSelected}
              className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
            >
              {cleaning
                ? "Cleaning..."
                : `Clean Selected Safe Files (${formatSize(selectedBytes)})`}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
