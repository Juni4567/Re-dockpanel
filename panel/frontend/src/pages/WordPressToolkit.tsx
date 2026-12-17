import { useState, useEffect, useCallback } from "react";
import { api, ApiError } from "../api";
import { Link } from "react-router-dom";
import { timeAgo } from "../utils/format";
import SiteThumbnail from "../components/SiteThumbnail";
import SiteFavicon from "../components/SiteFavicon";
import { showGlobalNotification } from "../context/NotificationContext";
import ConfirmDialog from "../components/ConfirmDialog";
import Tabs from "../components/Tabs";
import { isDesktopApp } from "../utils/desktop";
import {
  buildWpSiteUrl,
  formatSearchReplaceOutcome,
  normalizeSecurityChecks,
  type NormalizedSearchReplaceOutcome,
} from "../utils/wordpress";
import { WpFleetExtensionManager } from "../components/WpExtensionTable";
import { useDesktopPorts } from "../hooks/useDesktopPorts";
import { wordpressApi } from "../services/wordpressApi";
import type { WpSiteSummary as WPSite, HardeningHistoryRow } from "../types/site";
import { MetricInfoTip } from "../components/FieldHelp";

// ─── Interfaces ───────────────────────────────────────────────────────────────

interface SecurityItem {
  name: string;
  label: string;
  description?: string;
  status: string;
  auto_fixable: boolean;
  severity?: string;
}

interface KnownVuln {
  title: string;
  severity: string;
  fixed_in?: string | null;
  vuln_type: string;
}

interface PluginVulnResult {
  slug: string;
  name: string;
  installed_version: string;
  latest_version?: string | null;
  outdated: boolean;
  vulnerabilities: KnownVuln[];
}

interface VulnItem {
  severity: string;
  title: string;
  plugin: string;
}

interface VulnScanResult {
  domain: string;
  plugin_vulns: PluginVulnResult[];
  total_vulns: number;
  critical_count: number;
  high_count: number;
  scanned_at: string;
}

function flattenVulns(result: VulnScanResult): VulnItem[] {
  return (result.plugin_vulns ?? []).flatMap((p) =>
    (p.vulnerabilities ?? []).map((v) => ({
      severity: v.severity,
      title: v.title,
      plugin: p.name || p.slug,
    }))
  );
}

interface SecurityCheckResponse {
  checks?: SecurityItem[];
}

interface BulkUpdateResult {
  site_id: string;
  domain?: string;
  ok: boolean;
  updated?: number;
  message?: string;
}

interface HardenResult {
  name: string;
  applied: boolean;
  message: string;
}

// ─── Spinner ──────────────────────────────────────────────────────────────────

function Spinner({ className = "w-4 h-4" }: { className?: string }) {
  return (
    <svg className={`${className} animate-spin`} fill="none" viewBox="0 0 24 24">
      <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
      <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8v4a4 4 0 00-4 4H4z" />
    </svg>
  );
}

// ─── SiteSelector ─────────────────────────────────────────────────────────────

function SiteSelector({
  sites,
  value,
  onChange,
}: {
  sites: WPSite[];
  value: string;
  onChange: (id: string) => void;
}) {
  return (
    <select
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className="bg-dark-700 border border-dark-500 text-dark-100 text-sm rounded-lg px-3 py-2 focus:outline-none focus:ring-1 focus:ring-rust-500 focus:border-rust-500"
    >
      <option value="">— Select a site —</option>
      {sites.map((s) => (
        <option key={s.site_id} value={s.site_id}>
          {s.domain}
        </option>
      ))}
    </select>
  );
}

// ─── ToolsTab ─────────────────────────────────────────────────────────────────

interface OptimizeResult {
  tables_optimized?: number;
  message?: string;
}

function ToolsTab({ sites }: { sites: WPSite[] }) {
  const [siteId, setSiteId] = useState(sites[0]?.site_id ?? "");

  // Maintenance mode
  const [maintenanceEnabled, setMaintenanceEnabled] = useState<boolean | null>(null);
  const [maintenanceLoading, setMaintenanceLoading] = useState(false);

  // Clear cache
  const [cacheLoading, setCacheLoading] = useState(false);
  const [lastClearedAt, setLastClearedAt] = useState<string | null>(null);

  // Optimize DB
  const [optimizeLoading, setOptimizeLoading] = useState(false);
  const [optimizeResult, setOptimizeResult] = useState<OptimizeResult | null>(null);

  // Search & Replace
  const [srSearch, setSrSearch] = useState("");
  const [srReplace, setSrReplace] = useState("");
  const [srDryRun, setSrDryRun] = useState(true);
  const [srLoading, setSrLoading] = useState(false);
  const [srResult, setSrResult] = useState<NormalizedSearchReplaceOutcome | null>(null);

  // Reset admin password
  const [newPassword, setNewPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [resetLoading, setResetLoading] = useState(false);
  const [confirmResetPassword, setConfirmResetPassword] = useState(false);

  // Reset per-site state and load live maintenance mode status when site changes
  useEffect(() => {
    setMaintenanceEnabled(null);
    setLastClearedAt(null);
    setOptimizeResult(null);
    setSrResult(null);
    setNewPassword("");
    if (!siteId) return;
    let cancelled = false;
    api
      .get<{ maintenance_mode?: boolean }>(`/sites/${siteId}/wordpress/features-status`)
      .then((feat) => {
        if (!cancelled && typeof feat?.maintenance_mode === "boolean") {
          setMaintenanceEnabled(feat.maintenance_mode);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [siteId]);

  const siteDomain = sites.find((s) => s.site_id === siteId)?.domain;

  const toggleMaintenance = async () => {
    const newState = !maintenanceEnabled;
    setMaintenanceLoading(true);
    try {
      await api.post(`/sites/${siteId}/wordpress/maintenance`, { enabled: newState });
      setMaintenanceEnabled(newState);
      showGlobalNotification("success", `Maintenance mode ${newState ? "enabled" : "disabled"}`, "Maintenance Mode Updated", undefined, {
        category: "site",
        target: siteDomain,
        dedupeKey: `wp-maintenance:${siteDomain || siteId}`,
      });
    } catch (e) {
      showGlobalNotification("error", e instanceof ApiError ? e.message : "Failed to toggle maintenance mode", "Maintenance Mode Error", undefined, {
        category: "site",
        target: siteDomain,
      });
    } finally {
      setMaintenanceLoading(false);
    }
  };

  const clearCache = async () => {
    setCacheLoading(true);
    try {
      await api.post(`/sites/${siteId}/wordpress/clear-cache`, {});
      const now = new Date().toISOString();
      setLastClearedAt(now);
      showGlobalNotification("success", "All caches cleared successfully", "Cache Cleared", undefined, {
        category: "site",
        target: siteDomain,
        dedupeKey: `wp-cache:${siteDomain || siteId}`,
      });
    } catch (e) {
      showGlobalNotification("error", e instanceof ApiError ? e.message : "Failed to clear cache", "Cache Clear Failed", undefined, {
        category: "site",
        target: siteDomain,
      });
    } finally {
      setCacheLoading(false);
    }
  };

  const optimizeDb = async () => {
    setOptimizeLoading(true);
    setOptimizeResult(null);
    try {
      const res = await api.post<OptimizeResult>(`/sites/${siteId}/wordpress/optimize-db`, {});
      setOptimizeResult(res);
      showGlobalNotification("success", res.message ?? `Database optimized (${res.tables_optimized ?? 0} tables)`, "Database Optimized", undefined, {
        category: "site",
        target: siteDomain,
        dedupeKey: `wp-opt-db:${siteDomain || siteId}`,
      });
    } catch (e) {
      showGlobalNotification("error", e instanceof ApiError ? e.message : "Failed to optimize database", "Database Optimization Failed", undefined, {
        category: "site",
        target: siteDomain,
      });
    } finally {
      setOptimizeLoading(false);
    }
  };

  const runSearchReplace = async () => {
    if (!srSearch.trim()) {
      showGlobalNotification("warn", "Please enter a search term");
      return;
    }
    setSrLoading(true);
    setSrResult(null);
    try {
      const raw = await api.post<Record<string, unknown>>(`/sites/${siteId}/wordpress/search-replace`, {
        search: srSearch,
        replace: srReplace,
        dry_run: srDryRun,
      });
      const outcome = formatSearchReplaceOutcome(raw, srDryRun);
      setSrResult(outcome);
      if (!outcome.ok) {
        showGlobalNotification("error", outcome.error || "Search & replace failed", "Search & Replace Error", undefined, {
          category: "site",
          target: siteDomain,
        });
      } else {
        showGlobalNotification(srDryRun ? "info" : "success", outcome.message, "Search & Replace", undefined, {
          category: "site",
          target: siteDomain,
        });
      }
    } catch (e) {
      showGlobalNotification("error", e instanceof ApiError ? e.message : "Search & replace failed", "Search & Replace Error", undefined, {
        category: "site",
        target: siteDomain,
      });
    } finally {
      setSrLoading(false);
    }
  };

  const passwordStrength = (pw: string): { label: string; color: string; width: string } => {
    if (pw.length === 0) return { label: "", color: "bg-dark-600", width: "0%" };
    if (pw.length < 8) return { label: "Weak", color: "bg-danger-500", width: "25%" };
    if (pw.length < 12) return { label: "Fair", color: "bg-warn-500", width: "50%" };
    if (pw.length < 16) return { label: "Good", color: "bg-rust-500", width: "75%" };
    return { label: "Strong", color: "bg-rust-400", width: "100%" };
  };

  const strength = passwordStrength(newPassword);

  const doResetPassword = async () => {
    setConfirmResetPassword(false);
    if (!newPassword) return;
    setResetLoading(true);
    try {
      await api.post(`/sites/${siteId}/wordpress/reset-admin-password`, { new_password: newPassword });
      showGlobalNotification("success", "Admin password reset successfully", "Password Reset", undefined, {
        category: "site",
        target: siteDomain,
      });
      setNewPassword("");
    } catch (e) {
      showGlobalNotification("error", e instanceof ApiError ? e.message : "Failed to reset admin password", "Password Reset Error", undefined, {
        category: "site",
        target: siteDomain,
      });
    } finally {
      setResetLoading(false);
    }
  };

  if (!siteId) {
    return (
      <div>
        <div className="mb-5">
          <SiteSelector sites={sites} value={siteId} onChange={setSiteId} />
        </div>
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-10 text-center text-sm text-dark-300">
          Select a site above to access tools.
        </div>
      </div>
    );
  }

  return (
    <div>
      {/* Site selector */}
      <div className="mb-6">
        <SiteSelector sites={sites} value={siteId} onChange={setSiteId} />
      </div>

      <div className="grid grid-cols-1 md:grid-cols-2 gap-4">

        {/* Card 1: Maintenance Mode */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-5">
          <div className="flex items-center gap-3 mb-3">
            <div className="p-2 bg-dark-700 rounded-lg">
              <svg className="w-5 h-5 text-dark-200" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M11.42 15.17 17.25 21A2.652 2.652 0 0 0 21 17.25l-5.877-5.877M11.42 15.17l2.496-3.03c.317-.384.74-.626 1.208-.766M11.42 15.17l-4.655 5.653a2.548 2.548 0 1 1-3.586-3.586l6.837-5.63m5.108-.233c.55-.164 1.163-.188 1.743-.14a4.5 4.5 0 0 0 4.486-6.336l-3.276 3.277a3.004 3.004 0 0 1-2.25-2.25l3.276-3.276a4.5 4.5 0 0 0-6.336 4.486c.091 1.076-.071 2.264-.904 2.95l-.102.085m-1.745 1.437L5.909 7.5H4.5L2.25 3.75l1.5-1.5L7.5 4.5v1.409l4.26 4.26m-1.745 1.437 1.745-1.437m6.615 8.206L15.75 15.75M4.867 19.125h.008v.008h-.008v-.008Z" />
              </svg>
            </div>
            <div>
              <h3 className="text-sm font-semibold text-dark-50">Maintenance Mode</h3>
              <p className="text-xs text-dark-400 mt-0.5">Safely put your site offline for updates</p>
            </div>
            {maintenanceEnabled !== null && (
              <span
                className={`ml-auto px-2 py-0.5 rounded text-[10px] font-mono font-medium ${
                  maintenanceEnabled
                    ? "bg-warn-500/15 text-warn-400"
                    : "bg-dark-600 text-dark-300"
                }`}
              >
                {maintenanceEnabled ? "ENABLED" : "DISABLED"}
              </span>
            )}
          </div>
          <p className="text-xs text-dark-400 mb-4">
            Put your site in maintenance mode to safely perform updates. Visitors will see a "Site under maintenance" page.
          </p>
          <button
            onClick={toggleMaintenance}
            disabled={maintenanceLoading}
            className={`w-full px-4 py-2 rounded-lg text-sm font-medium flex items-center justify-center gap-2 transition-colors ${
              maintenanceEnabled
                ? "bg-dark-700 text-dark-100 hover:bg-dark-600"
                : "bg-rust-500 text-white hover:bg-rust-600"
            } disabled:opacity-50`}
          >
            {maintenanceLoading ? <Spinner /> : null}
            {maintenanceEnabled === null
              ? "Enable Maintenance Mode"
              : maintenanceEnabled
              ? "Disable Maintenance Mode"
              : "Enable Maintenance Mode"}
          </button>
        </div>

        {/* Card 2: Clear Cache */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-5">
          <div className="flex items-center gap-3 mb-3">
            <div className="p-2 bg-dark-700 rounded-lg">
              <svg className="w-5 h-5 text-dark-200" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M12 16.5V9.75m0 0 3 3m-3-3-3 3M6.75 19.5a4.5 4.5 0 0 1-1.41-8.775 5.25 5.25 0 0 1 10.233-2.33 3 3 0 0 1 3.758 3.848A3.752 3.752 0 0 1 18 19.5H6.75Z" />
              </svg>
            </div>
            <div>
              <h3 className="text-sm font-semibold text-dark-50">Clear Cache</h3>
              <p className="text-xs text-dark-400 mt-0.5">Flush object cache, transients & plugin caches</p>
            </div>
          </div>
          {lastClearedAt && (
            <p className="text-xs text-dark-400 mb-3 font-mono">Last cleared: {timeAgo(lastClearedAt)}</p>
          )}
          <p className="text-xs text-dark-400 mb-4">
            Clears WordPress object cache, database transients, and any caching plugin caches (WP Super Cache, W3TC, etc.).
          </p>
          <button
            onClick={clearCache}
            disabled={cacheLoading}
            className="w-full px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 flex items-center justify-center gap-2 transition-colors"
          >
            {cacheLoading ? <Spinner /> : null}
            Clear All Caches
          </button>
        </div>

        {/* Card 3: Optimize Database */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-5">
          <div className="flex items-center gap-3 mb-3">
            <div className="p-2 bg-dark-700 rounded-lg">
              <svg className="w-5 h-5 text-dark-200" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M20.25 6.375c0 2.278-3.694 4.125-8.25 4.125S3.75 8.653 3.75 6.375m16.5 0c0-2.278-3.694-4.125-8.25-4.125S3.75 4.097 3.75 6.375m16.5 0v11.25c0 2.278-3.694 4.125-8.25 4.125s-8.25-1.847-8.25-4.125V6.375m16.5 0v3.75m-16.5-3.75v3.75m16.5 0v3.75C20.25 16.153 16.556 18 12 18s-8.25-1.847-8.25-4.125v-3.75m16.5 0c0 2.278-3.694 4.125-8.25 4.125s-8.25-1.847-8.25-4.125" />
              </svg>
            </div>
            <div>
              <h3 className="text-sm font-semibold text-dark-50">Optimize Database</h3>
              <p className="text-xs text-dark-400 mt-0.5">Run OPTIMIZE TABLE on all WordPress tables</p>
            </div>
          </div>
          {optimizeResult && (
            <div className="mb-3 px-3 py-2 bg-rust-500/10 border border-rust-500/20 rounded text-xs font-mono text-dark-200">
              {optimizeResult.message ?? `${optimizeResult.tables_optimized ?? 0} table(s) optimized`}
            </div>
          )}
          <p className="text-xs text-dark-400 mb-4">
            Reclaims wasted space and defragments table data. Runs via WP-CLI against all WordPress database tables.
          </p>
          <button
            onClick={optimizeDb}
            disabled={optimizeLoading}
            className="w-full px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 flex items-center justify-center gap-2 transition-colors"
          >
            {optimizeLoading ? <Spinner /> : null}
            Optimize Database Tables
          </button>
        </div>

        {/* Card 4: Search & Replace */}
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-5">
          <div className="flex items-center gap-3 mb-3">
            <div className="p-2 bg-dark-700 rounded-lg">
              <svg className="w-5 h-5 text-dark-200" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="m15.75 15.75-2.489-2.489m0 0a3.375 3.375 0 1 0-4.773-4.773 3.375 3.375 0 0 0 4.774 4.774ZM21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z" />
              </svg>
            </div>
            <div>
              <h3 className="text-sm font-semibold text-dark-50">Search & Replace</h3>
              <p className="text-xs text-dark-400 mt-0.5">Find and replace content in the database</p>
            </div>
          </div>

          <div className="p-3 mb-3 bg-warn-500/10 border border-warn-500/20 rounded text-xs text-warn-400">
            ⚠ This modifies database content. Use dry run first to preview changes before applying them.
          </div>

          <div className="space-y-3 mb-4">
            <div>
              <label htmlFor="dp-wordpresstoolkit-1" className="block text-xs text-dark-300 mb-1">Search for</label>
              <input id="dp-wordpresstoolkit-1"
                type="text"
                value={srSearch}
                onChange={(e) => setSrSearch(e.target.value)}
                placeholder="e.g. http://old-domain.com"
                className="w-full bg-dark-700 border border-dark-500 text-dark-100 text-sm rounded px-3 py-2 focus:outline-none focus:ring-1 focus:ring-rust-500 focus:border-rust-500 placeholder:text-dark-500"
              />
            </div>
            <div>
              <label htmlFor="dp-wordpresstoolkit-2" className="block text-xs text-dark-300 mb-1">Replace with</label>
              <input id="dp-wordpresstoolkit-2"
                type="text"
                value={srReplace}
                onChange={(e) => setSrReplace(e.target.value)}
                placeholder="e.g. https://new-domain.com"
                className="w-full bg-dark-700 border border-dark-500 text-dark-100 text-sm rounded px-3 py-2 focus:outline-none focus:ring-1 focus:ring-rust-500 focus:border-rust-500 placeholder:text-dark-500"
              />
            </div>
            <label className="flex items-center gap-2 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={srDryRun}
                onChange={(e) => setSrDryRun(e.target.checked)}
                className="w-4 h-4 rounded border-dark-500 bg-dark-700 text-rust-500 focus:ring-rust-500 focus:ring-offset-0"
              />
              <span className="text-xs text-dark-200">Dry Run</span>
              <span className="text-xs text-dark-400">(preview matches without making changes)</span>
            </label>
          </div>

          {srResult && (
            <div
              className={`mb-3 px-3 py-2 rounded text-xs font-mono space-y-1.5 border ${
                srResult.ok
                  ? "bg-dark-700 border-dark-600 text-dark-200"
                  : "bg-danger-500/10 border-danger-500/20 text-danger-400"
              }`}
            >
              <div>{srResult.message}</div>
              {srResult.output && (
                <pre className="whitespace-pre-wrap max-h-40 overflow-y-auto text-[11px] bg-dark-900/70 p-2 rounded text-dark-300">
                  {srResult.output}
                </pre>
              )}
            </div>
          )}

          <button
            onClick={runSearchReplace}
            disabled={srLoading || !srSearch.trim()}
            className="w-full px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 flex items-center justify-center gap-2 transition-colors"
          >
            {srLoading ? <Spinner /> : null}
            {srDryRun ? "Preview (Dry Run)" : "Run Search & Replace"}
          </button>
        </div>

        {/* Card 5: Reset Admin Password */}
        <div className="bg-dark-800 rounded-lg border border-danger-500/20 p-5 md:col-span-2">
          <div className="flex items-center gap-3 mb-3">
            <div className="p-2 bg-danger-500/10 border border-danger-500/20 rounded-lg">
              <svg className="w-5 h-5 text-danger-400" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M15.75 5.25a3 3 0 0 1 3 3m3 0a6 6 0 0 1-7.029 5.912c-.563-.097-1.159.026-1.563.43L10.5 17.25H8.25v2.25H6v2.25H2.25v-2.818c0-.597.237-1.17.659-1.591l6.499-6.499c.404-.404.527-1 .43-1.563A6 6 0 0 1 21.75 8.25Z" />
              </svg>
            </div>
            <div>
              <h3 className="text-sm font-semibold text-dark-50">Reset Admin Password</h3>
              <p className="text-xs text-dark-400 mt-0.5">Change the WordPress admin account password</p>
            </div>
          </div>

          <div className="p-3 mb-4 bg-danger-500/10 border border-danger-500/20 rounded text-xs text-danger-400">
            ⚠ Dangerous: resetting the admin password will immediately invalidate all active admin sessions. Ensure you save the new password before proceeding.
          </div>

          <div className="flex flex-col sm:flex-row gap-3 items-end">
            <div className="flex-1">
              <label htmlFor="dp-wordpresstoolkit-3" className="block text-xs text-dark-300 mb-1">New Password</label>
              <div className="relative">
                <input id="dp-wordpresstoolkit-3"
                  type={showPassword ? "text" : "password"}
                  value={newPassword}
                  onChange={(e) => setNewPassword(e.target.value)}
                  className="w-full bg-dark-900 border border-dark-500 text-dark-100 text-sm rounded px-3 py-2 pr-10 focus:outline-none focus:ring-1 focus:ring-rust-500 focus:border-rust-500 placeholder:text-dark-500"
                />
                <button
                  type="button"
                  onClick={() => setShowPassword((v) => !v)}
                  aria-label={showPassword ? "Hide password" : "Show password"}
                  className="absolute right-2 top-1/2 -translate-y-1/2 text-dark-400 hover:text-dark-200 transition-colors"
                >
                  {showPassword ? (
                    <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                      <path strokeLinecap="round" strokeLinejoin="round" d="M3.98 8.223A10.477 10.477 0 0 0 1.934 12C3.226 16.338 7.244 19.5 12 19.5c.993 0 1.953-.138 2.863-.395M6.228 6.228A10.451 10.451 0 0 1 12 4.5c4.756 0 8.773 3.162 10.065 7.498a10.522 10.522 0 0 1-4.293 5.774M6.228 6.228 3 3m3.228 3.228 3.65 3.65m7.894 7.894L21 21m-3.228-3.228-3.65-3.65m0 0a3 3 0 1 0-4.243-4.243m4.242 4.242L9.88 9.88" />
                    </svg>
                  ) : (
                    <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                      <path strokeLinecap="round" strokeLinejoin="round" d="M2.036 12.322a1.012 1.012 0 0 1 0-.639C3.423 7.51 7.36 4.5 12 4.5c4.638 0 8.573 3.007 9.963 7.178.07.207.07.431 0 .639C20.577 16.49 16.64 19.5 12 19.5c-4.638 0-8.573-3.007-9.963-7.178Z" />
                      <path strokeLinecap="round" strokeLinejoin="round" d="M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z" />
                    </svg>
                  )}
                </button>
              </div>
              {/* Strength bar */}
              {newPassword.length > 0 && (
                <div className="mt-2">
                  <div className="h-1.5 bg-dark-600 rounded-full overflow-hidden">
                    <div
                      className={`h-full rounded-full transition-all ${strength.color}`}
                      style={{ width: strength.width }}
                    />
                  </div>
                  <span className="text-[10px] font-mono text-dark-400 mt-0.5 block">
                    Strength: {strength.label}
                  </span>
                </div>
              )}
            </div>
            <button
              onClick={() => setConfirmResetPassword(true)}
              disabled={resetLoading || !newPassword || newPassword.length < 8}
              className="px-4 py-2 bg-danger-500 text-white rounded-lg text-sm font-medium hover:bg-danger-600 disabled:opacity-50 flex items-center gap-2 transition-colors whitespace-nowrap"
            >
              {resetLoading ? <Spinner /> : null}
              Reset Password
            </button>
          </div>
        </div>
      </div>

      {/* Confirm reset password */}
      {confirmResetPassword && (
        <ConfirmDialog
          title="Reset Admin Password"
          label={`Are you sure you want to reset the WordPress admin password for ${sites.find((s) => s.site_id === siteId)?.domain ?? "this site"}?`}
          consequences={[
            "The admin password will be immediately changed on the server.",
            "All active admin sessions will be invalidated — anyone currently logged in as admin will be signed out.",
            "Make sure you have saved the new password before confirming.",
          ]}
          confirmLabel="Reset Password"
          onConfirm={doResetPassword}
          onCancel={() => setConfirmResetPassword(false)}
        />
      )}
    </div>
  );
}

// ─── Main Component ───────────────────────────────────────────────────────────

export default function WordPressToolkit() {
  const [tab, setTab] = useState<"overview" | "plugins" | "themes" | "tools" | "security">("overview");
  const [sites, setSites] = useState<WPSite[]>([]);
  const [loading, setLoading] = useState(true);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [updating, setUpdating] = useState(false);
  const [scanning, setScanning] = useState<string | null>(null);
  const [scanningAll, setScanningAll] = useState(false);
  const [search, setSearch] = useState("");
  const [statusFilter, setStatusFilter] = useState<"all" | "updates" | "vulns" | "clean">("all");
  const [sortBy, setSortBy] = useState<"domain" | "version" | "vulns" | "updates">("domain");
  const [sortOrder, setSortOrder] = useState<"asc" | "desc">("asc");
  const [viewMode, setViewMode] = useState<"grid" | "table">("table");
  const [scanResults, setScanResults] = useState<Record<string, VulnScanResult>>({});
  const [securityChecks, setSecurityChecks] = useState<Record<string, SecurityItem[]>>({});
  const [hardeningHistory, setHardeningHistory] = useState<Record<string, HardeningHistoryRow[]>>({});
  const [checkingAll, setCheckingAll] = useState(false);
  const [hardening, setHardening] = useState<string | null>(null);
  const [ssoLoading, setSsoLoading] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [success, setSuccess] = useState("");
  const desktop = isDesktopApp();
  const { activePort, sslPort } = useDesktopPorts(true);

  const siteUrl = (site: WPSite) =>
    buildWpSiteUrl(site.domain, {
      desktop,
      sslEnabled: site.ssl_enabled,
      activePort,
      sslPort,
    });

  const handleSsoLogin = async (site: WPSite) => {
    setSsoLoading(site.site_id);
    try {
      const res = await wordpressApi.ssoLogin(site.site_id);
      const targetUrl = res?.login_url || res?.url || `${siteUrl(site)}/wp-admin/`;
      window.open(targetUrl, "_blank", "noopener,noreferrer");
    } catch (e) {
      showGlobalNotification("warn", e instanceof ApiError ? e.message : "SSO unavailable; opening wp-admin");
      window.open(`${siteUrl(site)}/wp-admin/`, "_blank", "noopener,noreferrer");
    } finally {
      setSsoLoading(null);
    }
  };

  const handleScanAll = async () => {
    setScanningAll(true);
    try {
      const res = await api.post<{ scanned: number; total_vulns: number; critical_count: number }>("/wordpress/scan-all");
      showGlobalNotification(
        "success",
        `Scanned ${res.scanned} WordPress site${res.scanned !== 1 ? "s" : ""}. Detected ${res.total_vulns} vulnerabilities (${res.critical_count} critical).`
      );
      fetchSites();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Failed to scan all WordPress sites");
    } finally {
      setScanningAll(false);
    }
  };

  // Fetch WP sites
  const fetchSites = useCallback(async () => {
    try {
      const data = await api.get<WPSite[]>("/wordpress/sites");
      setSites(data);
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Failed to load WordPress sites");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    fetchSites();
  }, [fetchSites]);

  // Populate hardening history from inline site rows, fetching only sites where it is omitted
  useEffect(() => {
    if (sites.length === 0) {
      setHardeningHistory({});
      return;
    }
    let cancelled = false;
    const prefilled: Record<string, HardeningHistoryRow[]> = {};
    const missing: WPSite[] = [];
    for (const site of sites) {
      if (Array.isArray(site.hardening_history)) {
        prefilled[site.site_id] = site.hardening_history;
      } else {
        missing.push(site);
      }
    }
    setHardeningHistory(prefilled);
    if (missing.length === 0) {
      return;
    }
    (async () => {
      const entries = await Promise.all(
        missing.map(async (site) => {
          try {
            const rows = await api.get<HardeningHistoryRow[]>(
              `/sites/${site.site_id}/wordpress/hardening-history`
            );
            return [site.site_id, rows] as const;
          } catch {
            return [site.site_id, []] as const;
          }
        })
      );
      if (!cancelled) {
        setHardeningHistory({ ...prefilled, ...Object.fromEntries(entries) });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [sites]);

  // Bulk update
  const handleBulkUpdate = async (target: string) => {
    if (selected.size === 0) return;
    setUpdating(true);
    setError("");
    try {
      const res = await api.post<{ results?: BulkUpdateResult[] }>("/wordpress/bulk-update", {
        site_ids: Array.from(selected),
        target,
      });
      await fetchSites();
      setSelected(new Set());

      const results = res.results ?? [];
      const failed = results.filter((r) => !r.ok);
      const succeeded = results.length - failed.length;

      if (results.length === 0) {
        setSuccess("");
        setError("The server accepted the request but reported on no sites.");
      } else if (failed.length === 0) {
        setError("");
        setSuccess(`Updated ${succeeded} site(s) successfully`);
      } else {
        setSuccess("");
        setError(
          `Updated ${succeeded} of ${results.length} site(s). Failed: ` +
            failed
              .map((r) => `${r.domain ?? r.site_id} (${r.message || "unknown error"})`)
              .join("; ")
        );
      }
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Bulk update failed");
    } finally {
      setUpdating(false);
    }
  };

  // Vuln scan
  const handleScan = async (siteId: string) => {
    setScanning(siteId);
    setError("");
    try {
      const result = await api.post<VulnScanResult>(`/sites/${siteId}/wordpress/vuln-scan`);
      setScanResults((prev) => ({ ...prev, [siteId]: result }));
      await fetchSites();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Vulnerability scan failed");
    } finally {
      setScanning(null);
    }
  };

  // Security check for one site
  const handleSecurityCheck = async (siteId: string) => {
    try {
      const result = await api.get<SecurityCheckResponse | SecurityItem[]>(`/sites/${siteId}/wordpress/security-check`);
      const checks: SecurityItem[] = normalizeSecurityChecks(result);
      setSecurityChecks((prev) => ({ ...prev, [siteId]: checks }));
      try {
        const history = await api.get<HardeningHistoryRow[]>(
          `/sites/${siteId}/wordpress/hardening-history`
        );
        setHardeningHistory((prev) => ({ ...prev, [siteId]: history }));
      } catch {
        // Non-fatal
      }
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Security check failed");
    }
  };

  // Check all sites (bounded concurrency pool of 4)
  const handleCheckAll = async () => {
    if (sites.length === 0) return;
    setCheckingAll(true);
    try {
      const concurrency = Math.min(4, sites.length);
      let cursor = 0;
      const runWorker = async () => {
        while (cursor < sites.length) {
          const site = sites[cursor++];
          if (site) {
            await handleSecurityCheck(site.site_id);
          }
        }
      };
      await Promise.all(Array.from({ length: concurrency }, () => runWorker()));
    } finally {
      setCheckingAll(false);
    }
  };

  // Apply hardening
  const handleHarden = async (siteId: string, fixes: string[]) => {
    setHardening(siteId);
    setError("");
    try {
      const res = await api.post<HardenResult[]>(`/sites/${siteId}/wordpress/harden`, { fixes });
      const results = Array.isArray(res) ? res : [];
      const failed = results.filter((r) => !r.applied);

      if (results.length === 0) {
        setSuccess("");
        setError("The server accepted the request but reported no fixes applied.");
      } else if (failed.length === 0) {
        setError("");
        setSuccess(`Hardening applied (${results.length} fix(es))`);
      } else {
        setSuccess("");
        setError(
          `Applied ${results.length - failed.length} of ${results.length} fix(es). Not applied: ` +
            failed.map((r) => `${r.name} (${r.message || "no reason given"})`).join("; ")
        );
      }
      await handleSecurityCheck(siteId);
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Hardening failed");
    } finally {
      setHardening(null);
    }
  };

  // Toggle selection
  const toggleSelect = (siteId: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(siteId)) next.delete(siteId);
      else next.add(siteId);
      return next;
    });
  };

  const toggleSelectAll = () => {
    if (selected.size === sites.length) {
      setSelected(new Set());
    } else {
      setSelected(new Set(sites.map((s) => s.site_id)));
    }
  };

  if (loading) {
    return (
      <div className="animate-fade-up">
        <div className="page-header">
          <div>
            <h1 className="page-header-title">WordPress Toolkit</h1>
            <p className="page-header-subtitle">
              Monitor, update, harden, and access all WordPress installations from one fleet view.
            </p>
          </div>
        </div>
        <div className="p-6 lg:p-8">
          <div className="bg-dark-800 rounded-lg border border-dark-600 p-6 animate-pulse">
            <div className="h-6 bg-dark-700 rounded w-48 mb-4" />
            <div className="h-4 bg-dark-700 rounded w-32" />
          </div>
        </div>
      </div>
    );
  }

  const totalVulns = sites.reduce((acc, s) => acc + s.vulns, 0);
  const criticalVulns = sites.reduce((acc, s) => acc + s.critical_vulns, 0);
  const updatesAvailable = sites.filter((s) => s.update_available).length;
  const vulnerableSites = sites.filter((s) => s.vulns > 0).length;
  const cleanSites = sites.filter((s) => !s.update_available && s.vulns === 0).length;

  const tabs: { key: typeof tab; label: string }[] = [
    { key: "overview", label: `Fleet Sites (${sites.length})` },
    { key: "plugins", label: "Plugins" },
    { key: "themes", label: "Themes" },
    { key: "security", label: totalVulns > 0 ? `Security (${totalVulns})` : "Security" },
    { key: "tools", label: "Maintenance Tools" },
  ];

  const selectOutdatedSites = () => {
    const outdatedIds = sites.filter((s) => s.update_available).map((s) => s.site_id);
    setSelected(new Set(outdatedIds));
    setStatusFilter("updates");
    setTab("overview");
  };

  return (
    <div className="animate-fade-up">
      {/* Clean Fleet Header */}
      <div className="page-header">
        <div>
          <div className="flex items-center gap-2">
            <h1 className="page-header-title">WordPress Toolkit</h1>
            <MetricInfoTip
              label="WordPress Fleet Command Center"
              description="Central workspace to monitor core/plugin updates, run vulnerability scans, enforce hardening, and launch 1-click WP-Admin SSO across all WordPress sites."
              items={[
                "Click any KPI card below to filter the fleet instantly.",
                "Use bulk selection to update plugins, themes, or WordPress core across multiple sites in one shot.",
                "Click Manage on any site to open its full embedded WordPress workspace inside the site view.",
              ]}
            />
          </div>
          <p className="page-header-subtitle">
            Monitor, update, harden, and access all WordPress installations from one fleet view.
          </p>
        </div>

        <div className="flex items-center gap-2 flex-wrap">
          {updatesAvailable > 0 && (
            <button
              type="button"
              onClick={selectOutdatedSites}
              className="px-3 py-1.5 rounded-lg bg-warn-500/15 hover:bg-warn-500/25 border border-warn-500/30 text-warn-300 text-xs font-semibold transition-colors"
            >
              Select {updatesAvailable} Outdated
            </button>
          )}
          <button
            type="button"
            onClick={() => void fetchSites()}
            className="px-3 py-1.5 rounded-lg bg-dark-800 hover:bg-dark-700 border border-dark-600 text-dark-200 text-xs font-medium transition-colors"
          >
            Refresh
          </button>
          <button
            type="button"
            onClick={handleScanAll}
            disabled={scanningAll || sites.length === 0}
            className="inline-flex items-center gap-1.5 px-3.5 py-1.5 bg-rust-500 hover:bg-rust-600 disabled:opacity-50 text-white rounded-lg text-xs font-semibold transition-colors shadow-sm"
          >
            {scanningAll ? (
              <>
                <Spinner className="w-3.5 h-3.5" />
                Scanning Fleet...
              </>
            ) : (
              <>
                <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M21 21l-6-6m2-5a7 7 0 11-14 0 7 7 0 0114 0z" />
                </svg>
                Scan All Websites
              </>
            )}
          </button>
        </div>
      </div>

      <div className="p-6 lg:p-8 space-y-5">
      {/* Interactive Fleet KPI Strip */}
      {sites.length > 0 && (
        <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
          {(
            [
              {
                key: "all" as const,
                title: "Total WP Sites",
                activeBorder: "border-rust-500/50 ring-1 ring-rust-500/25",
                value: sites.length,
                valueClass: "text-dark-50",
                subtitle: "Click to view entire fleet",
                tip: {
                  label: "Detected WordPress Sites",
                  description:
                    "All active sites on this server/machine detected with a WordPress installation (wp-config.php / wp-includes).",
                },
              },
              {
                key: "clean" as const,
                title: "Up-to-Date",
                activeBorder: "border-emerald-500/50 ring-1 ring-emerald-500/25",
                value: cleanSites,
                valueClass: "text-emerald-400",
                subtitle:
                  sites.length > 0
                    ? `${Math.round((cleanSites / sites.length) * 100)}% of fleet clean`
                    : "No sites",
                tip: {
                  label: "Healthy WordPress Sites",
                  description:
                    "Sites with no pending core/plugin updates and zero known security vulnerabilities.",
                },
              },
              {
                key: "updates" as const,
                title: "Updates Pending",
                activeBorder: "border-warn-500/50 ring-1 ring-warn-500/25",
                value: updatesAvailable,
                valueClass: updatesAvailable > 0 ? "text-warn-400" : "text-dark-100",
                subtitle:
                  updatesAvailable > 0 ? "Click to filter outdated sites" : "All sites up to date",
                tip: {
                  label: "Sites With Available Updates",
                  description:
                    "WordPress sites with newer core, plugin, or theme releases available. Keep sites updated to prevent exploits.",
                  ctaLabel: updatesAvailable > 0 ? "Select Outdated" : undefined,
                  onCtaClick: updatesAvailable > 0 ? selectOutdatedSites : undefined,
                },
              },
              {
                key: "vulns" as const,
                title: "Vulnerabilities",
                activeBorder: "border-danger-500/50 ring-1 ring-danger-500/25",
                value: (
                  <>
                    {totalVulns}
                    {criticalVulns > 0 && (
                      <span className="text-xs text-danger-400 ml-1.5 font-normal">
                        ({criticalVulns} crit)
                      </span>
                    )}
                  </>
                ),
                valueClass:
                  criticalVulns > 0
                    ? "text-danger-400"
                    : totalVulns > 0
                      ? "text-warn-400"
                      : "text-dark-100",
                subtitle:
                  vulnerableSites > 0
                    ? `${vulnerableSites} site${vulnerableSites === 1 ? "" : "s"} affected`
                    : "No active advisories",
                tip: {
                  label: "Known Plugin & Core Vulnerabilities",
                  description:
                    "Findings from the latest vulnerability scan across installed plugins and WordPress core versions.",
                  ctaLabel: "Open Security Tab",
                  onCtaClick: () => setTab("security"),
                },
              },
            ] as const
          ).map((card) => {
            const active = tab === "overview" && statusFilter === card.key;
            return (
              <div
                key={card.key}
                className={`relative bg-dark-800/80 rounded-lg border transition-all ${
                  active ? card.activeBorder : "border-dark-600 hover:border-dark-500"
                }`}
              >
                <button
                  type="button"
                  aria-pressed={active}
                  onClick={() => {
                    setTab("overview");
                    setStatusFilter(card.key);
                  }}
                  className="w-full h-full text-left p-4 pr-10 rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500"
                >
                  <div className="text-[11px] text-dark-400 uppercase font-mono tracking-wider">
                    {card.title}
                  </div>
                  <div className={`text-2xl font-bold font-mono mt-1.5 ${card.valueClass}`}>
                    {card.value}
                  </div>
                  <p className="text-[11px] text-dark-400 mt-0.5">{card.subtitle}</p>
                </button>
                <div className="absolute top-4 right-4">
                  <MetricInfoTip {...card.tip} />
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Success */}
      {success && (
        <div className="px-4 py-3 rounded-lg text-sm border bg-rust-500/10 text-rust-400 border-rust-500/20 flex items-center justify-between">
          <span>{success}</span>
          <button type="button" aria-label="Dismiss success message" onClick={() => setSuccess("")} className="text-rust-400 hover:text-rust-300 ml-4">
            <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="M6 18 18 6M6 6l12 12" />
            </svg>
          </button>
        </div>
      )}
      {/* Error */}
      {error && (
        <div className="px-4 py-3 rounded-lg text-sm border bg-danger-500/10 text-danger-400 border-danger-500/20 flex items-center justify-between">
          <span>{error}</span>
          <button type="button" aria-label="Dismiss error message" onClick={() => setError("")} className="text-danger-400 hover:text-danger-300 ml-4">
            <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="M6 18 18 6M6 6l12 12" />
            </svg>
          </button>
        </div>
      )}

      {/* Tabs */}
      <Tabs
        ariaLabel="WordPress Toolkit sections"
        variant="pill"
        className=""
        activeKey={tab}
        onChange={setTab}
        items={tabs}
      />

      {/* No sites */}
      {sites.length === 0 && (
        <div className="bg-dark-800 rounded-lg border border-dark-600 p-12 text-center">
          <div className="w-16 h-16 bg-dark-700 rounded-2xl flex items-center justify-center mx-auto mb-4">
            <svg className="w-8 h-8 text-dark-300" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5}>
              <path strokeLinecap="round" strokeLinejoin="round" d="M12 21a9.004 9.004 0 0 0 8.716-6.747M12 21a9.004 9.004 0 0 1-8.716-6.747M12 21c2.485 0 4.5-4.03 4.5-9S14.485 3 12 3m0 18c-2.485 0-4.5-4.03-4.5-9S9.515 3 12 3m0 0a8.997 8.997 0 0 1 7.843 4.582M12 3a8.997 8.997 0 0 0-7.843 4.582m15.686 0A11.953 11.953 0 0 1 12 10.5c-2.998 0-5.74-1.1-7.843-2.918m15.686 0A8.959 8.959 0 0 1 21 12c0 .778-.099 1.533-.284 2.253m0 0A17.919 17.919 0 0 1 12 16.5a17.92 17.92 0 0 1-8.716-2.247m0 0A8.966 8.966 0 0 1 3 12c0-1.264.26-2.466.732-3.558" />
            </svg>
          </div>
          <h2 className="text-lg font-semibold text-dark-50 mb-2">No WordPress Sites</h2>
          <p className="text-sm text-dark-200 mb-4">
            No WordPress installations detected on your sites. Install WordPress on a site to manage it here.
          </p>
          <Link
            to="/sites"
            className="inline-flex px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600"
          >
            Go to Sites
          </Link>
        </div>
      )}

      {/* Overview Tab */}
      {tab === "overview" && sites.length > 0 && (
        <div className="space-y-4">
          {/* Context-aware Fleet Filter, Search, Sort & View Toolbar */}
          <div className="bg-dark-800/70 border border-dark-600 rounded-lg px-4 py-3 flex flex-col md:flex-row md:items-center justify-between gap-3">
            <div className="flex items-center gap-1.5 flex-wrap">
              {(
                [
                  { key: "all", label: `All (${sites.length})` },
                  { key: "updates", label: `Updates (${updatesAvailable})` },
                  { key: "vulns", label: `Vulnerable (${vulnerableSites})` },
                  { key: "clean", label: `Clean (${cleanSites})` },
                ] as const
              ).map((pill) => (
                <button
                  key={pill.key}
                  type="button"
                  onClick={() => setStatusFilter(pill.key)}
                  className={`px-2.5 py-1 rounded-md text-xs font-medium transition-colors ${
                    statusFilter === pill.key
                      ? "bg-rust-500/15 text-rust-300 border border-rust-500/35"
                      : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/60 border border-transparent"
                  }`}
                >
                  {pill.label}
                </button>
              ))}
            </div>

            <div className="flex items-center gap-2 flex-wrap">
              <input
                type="text"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="Filter by domain or WP version..."
                className="px-3 py-1.5 bg-dark-900 border border-dark-600 rounded-lg text-xs text-dark-100 placeholder-dark-400 focus:outline-none focus:border-rust-500 w-48 sm:w-56"
              />
              <select
                value={sortBy}
                onChange={(e) => setSortBy(e.target.value as "domain" | "version" | "vulns" | "updates")}
                className="px-2.5 py-1.5 bg-dark-900 border border-dark-600 rounded-lg text-xs text-dark-100 focus:outline-none font-mono"
                aria-label="Sort WordPress sites"
              >
                <option value="domain">Domain (A-Z)</option>
                <option value="version">WP Version</option>
                <option value="vulns">Vulnerabilities</option>
                <option value="updates">Updates Available</option>
              </select>
              <button
                type="button"
                onClick={() => setSortOrder((o) => (o === "asc" ? "desc" : "asc"))}
                className="px-2 py-1.5 bg-dark-900 border border-dark-600 rounded-lg text-dark-200 hover:text-dark-50 text-xs font-mono"
                title={sortOrder === "asc" ? "Ascending order" : "Descending order"}
                aria-label={sortOrder === "asc" ? "Sort ascending (click to switch to descending)" : "Sort descending (click to switch to ascending)"}
              >
                {sortOrder === "asc" ? "↑" : "↓"}
              </button>
              <div className="flex items-center bg-dark-900 border border-dark-600 rounded-lg p-0.5">
                <button
                  type="button"
                  aria-label="Table / List view"
                  onClick={() => setViewMode("table")}
                  className={`p-1.5 rounded ${viewMode === "table" ? "bg-dark-700 text-dark-50" : "text-dark-400 hover:text-dark-200"}`}
                  title="Table / List view"
                >
                  <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 6h16M4 12h16M4 18h16" />
                  </svg>
                </button>
                <button
                  type="button"
                  aria-label="Grid / Card view"
                  onClick={() => setViewMode("grid")}
                  className={`p-1.5 rounded ${viewMode === "grid" ? "bg-dark-700 text-dark-50" : "text-dark-400 hover:text-dark-200"}`}
                  title="Grid / Card view"
                >
                  <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 6a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2H6a2 2 0 01-2-2V6zM14 6a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2h-2a2 2 0 01-2-2V6zM4 16a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2H6a2 2 0 01-2-2v-2zM14 16a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2h-2a2 2 0 01-2-2v-2z" />
                  </svg>
                </button>
              </div>
            </div>
          </div>

          {/* Bulk actions */}
          {selected.size > 0 && (
            <div className="bg-dark-800 rounded-lg border border-rust-500/35 px-4 py-3 flex items-center gap-3 flex-wrap">
              <span className="text-xs font-semibold text-rust-300 font-mono">
                {selected.size} site{selected.size === 1 ? "" : "s"} selected
              </span>
              <div className="flex items-center gap-2 flex-wrap">
                <button
                  onClick={() => handleBulkUpdate("plugins")}
                  disabled={updating}
                  className="px-3 py-1.5 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50"
                >
                  {updating ? "Updating..." : "Update Plugins"}
                </button>
                <button
                  onClick={() => handleBulkUpdate("themes")}
                  disabled={updating}
                  className="px-3 py-1.5 bg-rust-500 text-white rounded-lg text-xs font-medium hover:bg-rust-600 disabled:opacity-50"
                >
                  Update Themes
                </button>
                <button
                  onClick={() => handleBulkUpdate("core")}
                  disabled={updating}
                  className="px-3 py-1.5 bg-warn-500/15 text-warn-400 border border-warn-500/30 rounded-lg text-xs font-medium hover:bg-warn-500/25 disabled:opacity-50"
                >
                  Update Core
                </button>
                <button
                  onClick={() => handleBulkUpdate("all")}
                  disabled={updating}
                  className="px-3 py-1.5 bg-accent-600 text-white rounded-lg text-xs font-medium hover:bg-accent-700 disabled:opacity-50"
                >
                  Update All
                </button>
              </div>
              <button
                onClick={() => setSelected(new Set())}
                className="ml-auto text-xs text-dark-300 hover:text-dark-100"
              >
                Clear
              </button>
            </div>
          )}

          {/* Site list: Table or Grid View */}
          {(() => {
            const filteredSites = sites
              .filter((s) => {
                if (statusFilter === "updates" && !s.update_available) return false;
                if (statusFilter === "vulns" && s.vulns === 0) return false;
                if (statusFilter === "clean" && (s.update_available || s.vulns > 0)) return false;
                return (
                  s.domain.toLowerCase().includes(search.toLowerCase()) ||
                  s.wp_version.toLowerCase().includes(search.toLowerCase())
                );
              })
              .sort((a, b) => {
                let cmp = 0;
                if (sortBy === "domain") cmp = a.domain.localeCompare(b.domain);
                else if (sortBy === "version") cmp = a.wp_version.localeCompare(b.wp_version);
                else if (sortBy === "vulns") cmp = a.vulns - b.vulns;
                else if (sortBy === "updates") cmp = (a.update_available ? 1 : 0) - (b.update_available ? 1 : 0);
                return sortOrder === "asc" ? cmp : -cmp;
              });

            if (filteredSites.length === 0) {
              return (
                <div className="bg-dark-800/70 rounded-lg border border-dark-600 p-8 text-center">
                  <p className="text-sm text-dark-300">No WordPress sites match the current filter.</p>
                  <button
                    type="button"
                    onClick={() => { setStatusFilter("all"); setSearch(""); }}
                    className="mt-3 px-3 py-1.5 rounded-lg bg-dark-700 hover:bg-dark-600 text-xs text-dark-100"
                  >
                    Reset Filters
                  </button>
                </div>
              );
            }

            if (viewMode === "table") {
              return (
                <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-x-auto">
                  <table className="w-full text-left text-xs font-mono">
                    <thead className="bg-dark-900 border-b border-dark-600 text-dark-300">
                      <tr>
                        <th className="p-3 w-8">
                          <input
                            type="checkbox"
                            aria-label="Select all WordPress sites"
                            checked={selected.size === filteredSites.length && filteredSites.length > 0}
                            onChange={toggleSelectAll}
                            className="rounded border-dark-500 bg-dark-800"
                          />
                        </th>
                        <th className="p-3 font-semibold uppercase tracking-wider">Site / Domain</th>
                        <th className="p-3 font-semibold uppercase tracking-wider w-28">WordPress</th>
                        <th className="p-3 font-semibold uppercase tracking-wider w-28">Updates</th>
                        <th className="p-3 font-semibold uppercase tracking-wider w-36">Vulnerabilities</th>
                        <th className="p-3 font-semibold uppercase tracking-wider text-right w-48 whitespace-nowrap">Actions</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-dark-700/60 font-sans">
                      {filteredSites.map((site) => (
                        <tr key={site.site_id} className="hover:bg-dark-700/20 transition-colors">
                          <td className="p-3">
                            <input
                              type="checkbox"
                              aria-label={`Select WordPress site ${site.domain}`}
                              checked={selected.has(site.site_id)}
                              onChange={() => toggleSelect(site.site_id)}
                              className="rounded border-dark-500 bg-dark-800"
                            />
                          </td>
                          <td className="p-3 max-w-[260px]">
                            <div className="flex items-center gap-2.5 min-w-0">
                              <SiteFavicon domain={site.domain} />
                              <SiteThumbnail domain={site.domain} className="w-8 h-6 rounded border border-dark-600 shrink-0" />
                              <Link
                                to={`/sites/${site.site_id}?tab=wordpress`}
                                className="font-semibold text-rust-400 hover:text-rust-300 font-mono text-sm min-w-0 truncate"
                                title={site.domain}
                              >
                                {site.domain}
                              </Link>
                            </div>
                          </td>
                          <td className="p-3 font-mono text-dark-100">
                            v{site.wp_version}
                          </td>
                          <td className="p-3">
                            {site.update_available ? (
                              <span className="px-1.5 py-0.5 bg-warn-500/15 text-warn-400 rounded text-[11px] font-medium">
                                Update Available
                              </span>
                            ) : (
                              <span className="text-dark-300">Up-to-date</span>
                            )}
                          </td>
                          <td className="p-3 font-mono">
                            {site.vulns > 0 ? (
                              <span className={site.critical_vulns > 0 ? "text-danger-400 font-semibold" : "text-warn-400 font-semibold"}>
                                {site.vulns} vuln{site.vulns !== 1 ? "s" : ""}
                                {site.critical_vulns > 0 && ` (${site.critical_vulns} crit)`}
                              </span>
                            ) : (
                              <span className="text-dark-400">Clean</span>
                            )}
                          </td>
                          <td className="p-3 text-right whitespace-nowrap">
                            <div className="flex items-center justify-end gap-1.5 whitespace-nowrap">
                              <button
                                onClick={() => handleScan(site.site_id)}
                                disabled={scanning === site.site_id}
                                className="px-2 py-1 bg-dark-700 hover:bg-dark-600 text-dark-200 rounded text-xs font-medium disabled:opacity-50 transition-colors"
                                title="Scan plugins for vulnerabilities"
                              >
                                {scanning === site.site_id ? "..." : "Scan"}
                              </button>
                              <button
                                onClick={() => handleSsoLogin(site)}
                                disabled={ssoLoading === site.site_id}
                                className="px-2 py-1 bg-accent-600/20 text-accent-400 hover:bg-accent-600/30 rounded text-xs font-medium disabled:opacity-50 transition-colors"
                                title="One-click WP-Admin SSO login"
                              >
                                {ssoLoading === site.site_id ? "..." : "WP Admin"}
                              </button>
                              <Link
                                to={`/sites/${site.site_id}?tab=wordpress`}
                                className="px-2.5 py-1 bg-rust-500/20 text-rust-400 hover:bg-rust-500/30 rounded text-xs font-medium transition-colors"
                              >
                                Manage
                              </Link>
                              <a
                                href={siteUrl(site)}
                                target="_blank"
                                rel="noopener noreferrer"
                                className="p-1 text-dark-400 hover:text-dark-200"
                                title="Open in new tab"
                                aria-label={`Open ${site.domain} in new tab`}
                              >
                                <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M10 6H6a2 2 0 00-2 2v10a2 2 0 002 2h10a2 2 0 002-2v-4M14 4h6m0 0v6m0-6L10 14" />
                                </svg>
                              </a>
                            </div>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              );
            }

            return (
              <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
                {/* Select all header */}
                <div className="col-span-full flex items-center gap-2 mb-1">
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={selected.size === filteredSites.length && filteredSites.length > 0}
                      onChange={toggleSelectAll}
                      className="w-4 h-4 rounded border-dark-500 bg-dark-700 text-rust-500 focus:ring-rust-500 focus:ring-offset-0"
                    />
                    <span className="text-xs text-dark-300 font-mono">Select all</span>
                  </label>
                </div>

                {filteredSites.map((site) => (
                  <div
                    key={site.site_id}
                    className={`bg-dark-800 rounded-lg border p-4 transition-colors flex flex-col justify-between ${
                      selected.has(site.site_id)
                        ? "border-rust-500/50"
                        : "border-dark-500 hover:border-dark-400"
                    }`}
                  >
                    <div>
                      <div className="flex items-start gap-3">
                        <input
                          type="checkbox"
                          aria-label={`Select WordPress site ${site.domain}`}
                          checked={selected.has(site.site_id)}
                          onChange={() => toggleSelect(site.site_id)}
                          className="mt-1 w-4 h-4 rounded border-dark-500 bg-dark-700 text-rust-500 focus:ring-rust-500 focus:ring-offset-0"
                        />
                        <div className="flex-1 min-w-0">
                          <div className="flex items-center gap-2 mb-1">
                            <SiteFavicon domain={site.domain} />
                            <h3 className="text-sm font-semibold text-dark-50 truncate font-mono">
                              {site.domain}
                            </h3>
                            {site.update_available && (
                              <span className="shrink-0 px-1.5 py-0.5 bg-warn-500/15 text-warn-400 rounded text-[10px] font-medium">
                                UPDATE
                              </span>
                            )}
                          </div>
                          <div className="mb-2">
                            <SiteThumbnail domain={site.domain} className="w-full h-28 rounded border border-dark-600 object-cover" />
                          </div>
                          <div className="flex items-center gap-3 text-xs text-dark-200 font-mono mb-2">
                            <span>WP {site.wp_version}</span>
                            {site.vulns > 0 ? (
                              <span className={site.critical_vulns > 0 ? "text-danger-400" : "text-warn-400"}>
                                {site.vulns} vuln{site.vulns !== 1 ? "s" : ""}
                              </span>
                            ) : (
                              <span className="text-dark-400">No vulns</span>
                            )}
                          </div>
                          {scanResults[site.site_id] && (() => {
                            const vulns = flattenVulns(scanResults[site.site_id]);
                            return vulns.length > 0 ? (
                              <div className="mb-2 p-2 bg-danger-500/10 border border-danger-500/20 rounded space-y-1">
                                {vulns.slice(0, 3).map((v, idx) => (
                                  <div key={idx} className="text-[11px] text-danger-300 truncate" title={`${v.plugin}: ${v.title}`}>
                                    <span className="uppercase font-mono font-semibold mr-1">[{v.severity}]</span>
                                    {v.plugin}: {v.title}
                                  </div>
                                ))}
                                {vulns.length > 3 && (
                                  <div className="text-[10px] text-dark-400 font-mono">
                                    +{vulns.length - 3} more vulnerability findings
                                  </div>
                                )}
                              </div>
                            ) : (
                              <div className="mb-2 text-[11px] text-rust-400 font-mono">
                                ✓ Latest scan clean
                              </div>
                            );
                          })()}
                        </div>
                      </div>
                    </div>

                    <div className="pt-3 border-t border-dark-700/60 flex items-center justify-between gap-2 flex-wrap">
                      <div className="flex items-center gap-2">
                        <a
                          href={siteUrl(site)}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="text-xs text-dark-400 hover:text-dark-200 flex items-center gap-1"
                        >
                          Visit
                          <svg className="w-3 h-3" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                            <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M10 6H6a2 2 0 00-2 2v10a2 2 0 002 2h10a2 2 0 002-2v-4M14 4h6m0 0v6m0-6L10 14" />
                          </svg>
                        </a>
                        <button
                          onClick={() => handleScan(site.site_id)}
                          disabled={scanning === site.site_id}
                          className="text-xs text-dark-300 hover:text-dark-100 disabled:opacity-50"
                        >
                          {scanning === site.site_id ? "Scanning..." : "Scan"}
                        </button>
                      </div>
                      <div className="flex items-center gap-1.5">
                        <button
                          onClick={() => handleSsoLogin(site)}
                          disabled={ssoLoading === site.site_id}
                          className="px-2.5 py-1.5 bg-accent-600/20 hover:bg-accent-600/30 text-accent-400 rounded text-xs font-medium disabled:opacity-50 transition-colors"
                        >
                          {ssoLoading === site.site_id ? "..." : "WP Admin"}
                        </button>
                        <Link
                          to={`/sites/${site.site_id}?tab=wordpress`}
                          className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors"
                        >
                          Manage
                        </Link>
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            );
          })()}
        </div>
      )}

      {/* Plugins Tab */}
      {tab === "plugins" && sites.length > 0 && <WpFleetExtensionManager kind="plugin" sites={sites} />}

      {/* Themes Tab */}
      {tab === "themes" && sites.length > 0 && <WpFleetExtensionManager kind="theme" sites={sites} />}

      {/* Tools Tab */}
      {tab === "tools" && sites.length > 0 && <ToolsTab sites={sites} />}

      {/* Security Tab */}
      {tab === "security" && sites.length > 0 && (
        <>
          <div className="flex items-center justify-between mb-4">
            <p className="text-sm text-dark-200">
              Run security checks against your WordPress sites and apply hardening fixes.
            </p>
            <button
              onClick={handleCheckAll}
              disabled={checkingAll}
              className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50"
            >
              {checkingAll ? (
                <span className="flex items-center gap-2">
                  <Spinner />
                  Checking...
                </span>
              ) : (
                "Check All Sites"
              )}
            </button>
          </div>

          <div className="space-y-4">
            {sites.map((site) => {
              const checks = securityChecks[site.site_id];
              const failedChecks = checks?.filter((c) => c.status === "fail") || [];
              const openChecks = checks?.filter((c) => c.status !== "pass") || [];
              const fixableIds =
                checks?.filter((c) => c.status !== "pass" && c.auto_fixable).map((c) => c.name) || [];
              const history = hardeningHistory[site.site_id] || [];
              const lastChecked = history.reduce<string | null>(
                (latest, row) => (!latest || row.checked_at > latest ? row.checked_at : latest),
                null
              );

              return (
                <div
                  key={site.site_id}
                  className="bg-dark-800 rounded-lg border border-dark-500"
                >
                  <div className="flex items-center justify-between p-4 border-b border-dark-600">
                    <div className="flex items-center gap-3">
                      <h3 className="text-sm font-semibold text-dark-50">{site.domain}</h3>
                      <span className="text-xs text-dark-300 font-mono">WP {site.wp_version}</span>
                      {checks && (
                        <span
                          className={`px-2 py-0.5 rounded text-[10px] font-medium ${
                            openChecks.length === 0
                              ? "bg-rust-500/15 text-rust-400"
                              : failedChecks.length > 0
                              ? "bg-danger-500/15 text-danger-400"
                              : "bg-warn-500/15 text-warn-400"
                          }`}
                        >
                          {openChecks.length === 0
                            ? "All Passed"
                            : `${openChecks.length} Issue${openChecks.length !== 1 ? "s" : ""}`}
                        </span>
                      )}
                      <span
                        className="text-xs text-dark-400 font-mono"
                        title={lastChecked ? new Date(lastChecked).toLocaleString() : undefined}
                      >
                        {lastChecked ? `Checked ${timeAgo(lastChecked)}` : "Never checked"}
                      </span>
                    </div>
                    <div className="flex items-center gap-2">
                      {fixableIds.length > 0 && (
                        <button
                          onClick={() => handleHarden(site.site_id, fixableIds)}
                          disabled={hardening === site.site_id}
                          className="px-3 py-1.5 bg-accent-600 text-white rounded-lg text-xs font-medium hover:bg-accent-700 disabled:opacity-50"
                        >
                          {hardening === site.site_id ? "Fixing..." : `Fix ${fixableIds.length} Issue${fixableIds.length !== 1 ? "s" : ""}`}
                        </button>
                      )}
                      <button
                        onClick={() => handleScan(site.site_id)}
                        disabled={scanning === site.site_id}
                        className="px-3 py-1.5 bg-dark-700 text-dark-100 rounded-lg text-xs font-medium hover:bg-dark-600 disabled:opacity-50"
                      >
                        {scanning === site.site_id ? "Scanning..." : "Scan Vulns"}
                      </button>
                      <button
                        onClick={() => handleSecurityCheck(site.site_id)}
                        className="px-3 py-1.5 bg-dark-700 text-dark-100 rounded-lg text-xs font-medium hover:bg-dark-600"
                      >
                        {checks ? "Re-check" : "Check"}
                      </button>
                    </div>
                  </div>

                  {scanResults[site.site_id] && (() => {
                    const vulns = flattenVulns(scanResults[site.site_id]);
                    return (
                      <div className="px-4 py-3 border-b border-dark-600 bg-dark-900/40">
                        {vulns.length === 0 ? (
                          <div className="text-xs text-rust-400 font-mono">
                            ✓ Vulnerability scan clean ({timeAgo(scanResults[site.site_id].scanned_at)})
                          </div>
                        ) : (
                          <div className="space-y-1.5">
                            <div className="text-xs font-semibold text-danger-400">
                              {vulns.length} Known Vulnerability Finding{vulns.length !== 1 ? "s" : ""}
                            </div>
                            {vulns.map((v, idx) => (
                              <div key={idx} className="text-xs text-dark-200 flex items-center gap-2">
                                <span
                                  className={`px-1.5 py-0.5 rounded text-[10px] font-mono uppercase ${
                                    v.severity === "critical" || v.severity === "high"
                                      ? "bg-danger-500/15 text-danger-400"
                                      : "bg-warn-500/15 text-warn-400"
                                  }`}
                                >
                                  {v.severity}
                                </span>
                                <span className="font-mono text-dark-100">{v.plugin}</span>
                                <span className="text-dark-300 truncate">{v.title}</span>
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    );
                  })()}

                  {checks && checks.length > 0 && (
                    <div className="divide-y divide-dark-600">
                      {checks.map((check) => (
                        <div
                          key={check.name}
                          className="flex items-center gap-3 px-4 py-2.5 hover:bg-dark-700/30 transition-colors"
                        >
                          {/* Status icon */}
                          {check.status === "pass" ? (
                            <svg className="w-4 h-4 text-rust-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                              <path strokeLinecap="round" strokeLinejoin="round" d="m4.5 12.75 6 6 9-13.5" />
                            </svg>
                          ) : check.status === "warning" ? (
                            <svg className="w-4 h-4 text-warn-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                              <path strokeLinecap="round" strokeLinejoin="round" d="M12 9v3.75m-9.303 3.376c-.866 1.5.217 3.374 1.948 3.374h14.71c1.73 0 2.813-1.874 1.948-3.374L13.949 3.378c-.866-1.5-3.032-1.5-3.898 0L2.697 16.126ZM12 15.75h.007v.008H12v-.008Z" />
                            </svg>
                          ) : (
                            <svg className="w-4 h-4 text-danger-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                              <path strokeLinecap="round" strokeLinejoin="round" d="M6 18 18 6M6 6l12 12" />
                            </svg>
                          )}

                          <div className="flex-1 min-w-0">
                            <div className="text-sm text-dark-100">{check.label}</div>
                            {check.description && (
                              <div className="text-xs text-dark-400 mt-0.5">{check.description}</div>
                            )}
                          </div>

                          {check.status !== "pass" && check.auto_fixable && (
                            <button
                              onClick={() => handleHarden(site.site_id, [check.name])}
                              disabled={hardening === site.site_id}
                              className="shrink-0 px-2.5 py-1 bg-accent-600 text-white rounded text-xs font-medium hover:bg-accent-700 disabled:opacity-50"
                            >
                              Fix
                            </button>
                          )}
                        </div>
                      ))}
                    </div>
                  )}

                  {checks && checks.length === 0 && (
                    <div className="px-4 py-6 text-center text-sm text-dark-300">
                      No security checks returned for this site.
                    </div>
                  )}

                  {!checks && (
                    <div className="px-4 py-6 text-center text-sm text-dark-400">
                      Click "Check" to run a security audit on this site.
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </>
      )}
      </div>
    </div>
  );
}
