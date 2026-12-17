import { useState, useEffect, useCallback } from "react";
import { ApiError } from "../api";
import { showGlobalNotification } from "../context/NotificationContext";
import ConfirmDialog from "./ConfirmDialog";
import { wordpressApi, type WpExtensionAction, type WpExtensionKind } from "../services/wordpressApi";
import type { NormalizedWpItem } from "../utils/wordpress";
import type { WpSiteSummary } from "../types/site";

function MiniSpinner({ className = "w-4 h-4" }: { className?: string }) {
  return (
    <svg className={`${className} animate-spin`} fill="none" viewBox="0 0 24 24" aria-hidden="true">
      <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
      <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8v4a4 4 0 00-4 4H4z" />
    </svg>
  );
}

export interface WpExtensionTableProps {
  kind: WpExtensionKind;
  sites: WpSiteSummary[];
  initialSiteId?: string;
}

/**
 * Shared WordPress Plugin / Theme management table used by the fleet WordPress Toolkit
 * (`PluginsTab` & `ThemesTab`) to avoid duplicating fetch, filter, action, bulk update,
 * and delete confirmation flows.
 */
export function WpFleetExtensionManager({ kind, sites, initialSiteId }: WpExtensionTableProps) {
  const isPlugin = kind === "plugin";
  const singular = isPlugin ? "Plugin" : "Theme";
  const plural = isPlugin ? "plugins" : "themes";
  const pluralCap = isPlugin ? "Plugins" : "Themes";

  const [siteId, setSiteId] = useState(initialSiteId || sites[0]?.site_id || "");
  const [items, setItems] = useState<NormalizedWpItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [actionLoading, setActionLoading] = useState<string | null>(null);
  const [filter, setFilter] = useState<"all" | "active" | "inactive">("all");
  const [confirmDelete, setConfirmDelete] = useState<NormalizedWpItem | null>(null);

  useEffect(() => {
    if (!siteId && sites[0]?.site_id) {
      setSiteId(sites[0].site_id);
    }
  }, [siteId, sites]);

  const fetchItems = useCallback(
    async (id: string) => {
      if (!id) return;
      setLoading(true);
      try {
        const normalized = await wordpressApi.listExtensions(id, kind);
        setItems(normalized);
      } catch (e) {
        showGlobalNotification(
          "error",
          e instanceof ApiError ? e.message : `Failed to load ${plural}`,
        );
        setItems([]);
      } finally {
        setLoading(false);
      }
    },
    [kind, plural],
  );

  useEffect(() => {
    if (siteId) fetchItems(siteId);
  }, [siteId, fetchItems]);

  const siteDomain = sites.find((s) => s.site_id === siteId)?.domain;

  const runAction = async (action: WpExtensionAction, slug: string) => {
    setActionLoading(`${action}:${slug}`);
    try {
      const res = await wordpressApi.runExtensionAction(siteId, kind, action, slug);
      showGlobalNotification(
        "success",
        res?.message || `${singular} '${slug}' ${action}d successfully`,
        `WordPress ${singular} Action`,
        undefined,
        {
          category: "site",
          target: siteDomain,
          dedupeKey: `wp-${kind}:${siteDomain || siteId}:${slug}`,
        },
      );
      await fetchItems(siteId);
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof ApiError ? e.message : `Failed to ${action} ${singular.toLowerCase()}`,
        `WordPress ${singular} Action`,
        undefined,
        {
          category: "site",
          target: siteDomain,
        },
      );
    } finally {
      setActionLoading(null);
    }
  };

  const updateAll = async () => {
    setActionLoading("update-all");
    try {
      await wordpressApi.updateAllExtensions(siteId, kind);
      showGlobalNotification(
        "success",
        `All ${plural} updated successfully`,
        `WordPress ${singular} Action`,
        undefined,
        {
          category: "site",
          target: siteDomain,
          dedupeKey: `wp-${plural}-update-all:${siteDomain || siteId}`,
        },
      );
      await fetchItems(siteId);
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof ApiError ? e.message : `Failed to update all ${plural}`,
        `WordPress ${singular} Action`,
        undefined,
        {
          category: "site",
          target: siteDomain,
        },
      );
    } finally {
      setActionLoading(null);
    }
  };

  const visible = isPlugin
    ? items.filter((p) =>
        filter === "all" ? true : filter === "active" ? p.status === "active" : p.status === "inactive",
      )
    : items;

  const updatableCount = items.filter((p) => p.update_available).length;

  return (
    <div>
      <div className="flex flex-wrap items-center gap-3 mb-5">
        <div className="flex items-center gap-2">
          <label htmlFor={`wp-fleet-site-${kind}`} className="text-xs text-dark-300 font-mono uppercase tracking-wider shrink-0">
            Site:
          </label>
          <select
            id={`wp-fleet-site-${kind}`}
            value={siteId}
            onChange={(e) => setSiteId(e.target.value)}
            className="px-3 py-2 bg-dark-900 border border-dark-500 rounded-lg text-sm text-dark-50 font-mono focus:outline-none focus:border-rust-500 min-w-[200px]"
          >
            {sites.length === 0 && <option value="">No WordPress sites</option>}
            {sites.map((s) => (
              <option key={s.site_id} value={s.site_id}>
                {s.domain} (WP {s.wp_version})
              </option>
            ))}
          </select>
        </div>

        <button
          type="button"
          onClick={() => fetchItems(siteId)}
          disabled={!siteId || loading}
          className="px-3 py-2 bg-dark-700 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-600 disabled:opacity-50 flex items-center gap-2 transition-colors"
        >
          {loading ? (
            <MiniSpinner />
          ) : (
            <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2} aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" d="M16.023 9.348h4.992v-.001M2.985 19.644v-4.992m0 0h4.992m-4.993 0 3.181 3.183a8.25 8.25 0 0 0 13.803-3.7M4.031 9.865a8.25 8.25 0 0 1 13.803-3.7l3.181 3.182m0-4.991v4.99" />
            </svg>
          )}
          Refresh
        </button>

        {isPlugin && (
          <div className="flex gap-1 ml-auto">
            {(["all", "active", "inactive"] as const).map((f) => (
              <button
                key={f}
                type="button"
                onClick={() => setFilter(f)}
                className={`px-3 py-1.5 rounded text-xs font-medium font-mono capitalize transition-colors ${
                  filter === f
                    ? "bg-rust-500 text-white"
                    : "bg-dark-700 text-dark-300 hover:bg-dark-600"
                }`}
              >
                {f}
              </button>
            ))}
          </div>
        )}

        {updatableCount > 0 && (
          <button
            type="button"
            onClick={updateAll}
            disabled={actionLoading === "update-all"}
            className={`${isPlugin ? "" : "ml-auto "}px-3 py-2 bg-warn-500/15 text-warn-400 border border-warn-500/30 rounded-lg text-sm font-medium hover:bg-warn-500/25 disabled:opacity-50 flex items-center gap-2 transition-colors`}
          >
            {actionLoading === "update-all" ? <MiniSpinner /> : null}
            Update All {pluralCap} ({updatableCount})
          </button>
        )}
      </div>

      {!siteId ? (
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-10 text-center text-sm text-dark-300">
          Select a site above to manage its {plural}.
        </div>
      ) : loading ? (
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-10 flex items-center justify-center gap-3 text-dark-300 text-sm">
          <MiniSpinner className="w-5 h-5" /> Loading {plural}…
        </div>
      ) : visible.length === 0 ? (
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-10 text-center text-sm text-dark-300">
          No {plural} found{isPlugin && filter !== "all" ? ` with status "${filter}"` : ""}.
        </div>
      ) : (
        <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-x-auto">
          <table className="w-full text-sm">
            <thead>
              <tr className="border-b border-dark-600">
                <th className="px-4 py-3 text-left text-xs text-dark-300 font-mono uppercase tracking-widest font-medium">Status</th>
                <th className="px-4 py-3 text-left text-xs text-dark-300 font-mono uppercase tracking-widest font-medium">{singular}</th>
                <th className="px-4 py-3 text-left text-xs text-dark-300 font-mono uppercase tracking-widest font-medium hidden md:table-cell">Version</th>
                <th className="px-4 py-3 text-left text-xs text-dark-300 font-mono uppercase tracking-widest font-medium hidden lg:table-cell">Author</th>
                <th className="px-4 py-3 text-right text-xs text-dark-300 font-mono uppercase tracking-widest font-medium">Actions</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-dark-700">
              {visible.map((item) => {
                const isActing = actionLoading?.endsWith(`:${item.slug}`);
                const isActive = item.status === "active";
                return (
                  <tr key={item.slug || item.name} className="hover:bg-dark-700/40 transition-colors">
                    <td className="px-4 py-3">
                      <span
                        className={`inline-flex px-2 py-0.5 rounded text-[10px] font-mono font-medium ${
                          isActive
                            ? "bg-rust-500/15 text-rust-400"
                            : "bg-dark-600 text-dark-300"
                        }`}
                      >
                        {isActive ? "active" : "inactive"}
                      </span>
                    </td>
                    <td className="px-4 py-3">
                      <div className="text-dark-50 font-medium">{item.title || item.name}</div>
                      {item.slug && item.slug !== item.title && (
                        <div className="text-[11px] font-mono text-dark-400">{item.slug}</div>
                      )}
                      {item.description && (
                        <div className="text-xs text-dark-400 mt-0.5 max-w-xs truncate">{item.description}</div>
                      )}
                    </td>
                    <td className="px-4 py-3 hidden md:table-cell">
                      <span className="font-mono text-xs text-dark-200">{item.version}</span>
                      {item.update_available && item.latest_version && (
                        <span className="ml-1.5 font-mono text-xs text-warn-400">→ {item.latest_version}</span>
                      )}
                    </td>
                    <td className="px-4 py-3 hidden lg:table-cell text-xs text-dark-300 font-mono">{item.author ?? "—"}</td>
                    <td className="px-4 py-3">
                      <div className="flex items-center justify-end gap-1.5">
                        {isPlugin ? (
                          <button
                            type="button"
                            onClick={() => runAction(isActive ? "deactivate" : "activate", item.slug)}
                            disabled={!!isActing}
                            className="px-2.5 py-1 bg-dark-700 text-dark-100 rounded text-xs font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                          >
                            {isActing ? <MiniSpinner className="w-3 h-3" /> : isActive ? "Deactivate" : "Activate"}
                          </button>
                        ) : !isActive ? (
                          <button
                            type="button"
                            onClick={() => runAction("activate", item.slug)}
                            disabled={!!isActing}
                            className="px-2.5 py-1 bg-dark-700 text-dark-100 rounded text-xs font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                          >
                            {actionLoading === `activate:${item.slug}` ? <MiniSpinner className="w-3 h-3" /> : "Activate"}
                          </button>
                        ) : items.length > 1 ? (
                          <button
                            type="button"
                            onClick={() => runAction("deactivate", item.slug)}
                            disabled={!!isActing}
                            title="Switch away from active theme directly in the database"
                            className="px-2.5 py-1 bg-dark-700 text-dark-100 rounded text-xs font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                          >
                            {actionLoading === `deactivate:${item.slug}` ? <MiniSpinner className="w-3 h-3" /> : "Deactivate"}
                          </button>
                        ) : null}

                        {item.update_available && (
                          <button
                            type="button"
                            onClick={() => runAction("update", item.slug)}
                            disabled={!!isActing}
                            className="px-2.5 py-1 bg-warn-500/15 text-warn-400 border border-warn-500/30 rounded text-xs font-medium hover:bg-warn-500/25 disabled:opacity-50 transition-colors"
                          >
                            {actionLoading === `update:${item.slug}` ? <MiniSpinner className="w-3 h-3" /> : "Update"}
                          </button>
                        )}

                        {(!isActive || isPlugin) && (
                          <button
                            type="button"
                            onClick={() => setConfirmDelete(item)}
                            disabled={!!isActing}
                            className="px-2.5 py-1 bg-danger-500/10 text-danger-400 border border-danger-500/20 rounded text-xs font-medium hover:bg-danger-500/20 disabled:opacity-50 transition-colors"
                          >
                            Delete
                          </button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {confirmDelete && (
        <ConfirmDialog
          title={`Delete ${singular}`}
          label={`Are you sure you want to delete "${confirmDelete.name}"? This will permanently remove the ${singular.toLowerCase()} files.`}
          consequences={[
            `${singular} files will be permanently deleted from the server.`,
            isPlugin
              ? "Any functionality provided by this plugin will stop working immediately."
              : "Any customizations inside this theme folder will be lost.",
            "This action cannot be undone.",
          ]}
          confirmLabel={`Delete ${singular}`}
          onConfirm={async () => {
            const slug = confirmDelete.slug;
            setConfirmDelete(null);
            await runAction("delete", slug);
          }}
          onCancel={() => setConfirmDelete(null)}
        />
      )}
    </div>
  );
}

export interface WpSiteExtensionTableProps {
  kind: WpExtensionKind;
  items: NormalizedWpItem[];
  allFilteredCount: number;
  selected: Set<string>;
  onToggleSelect: (name: string, checked: boolean) => void;
  onToggleSelectAll: (checked: boolean) => void;
  busy: boolean;
  filter: string;
  onFilterChange: (value: string) => void;
  autoUpdateAll: boolean;
  onToggleAutoUpdateAll: () => void;
  onInstallClick: () => void;
  onBulkDelete: () => void;
  onToggleActive: (item: NormalizedWpItem) => void;
  onToggleAutoUpdate: (item: NormalizedWpItem) => void;
  onUpdate: (item: NormalizedWpItem) => void;
  onRollback: (item: NormalizedWpItem) => void;
  onDelete: (item: NormalizedWpItem) => void;
  getVulnBadge?: (item: NormalizedWpItem) => { count: number; critical: boolean; tooltip: string } | null;
  page?: number;
  totalPages?: number;
  onPageChange?: (page: number) => void;
}

/**
 * Shared site-scoped WordPress Plugin / Theme table used inside `WordPress.tsx`
 * (replaces the duplicated Plugins and Themes tab JSX).
 */
export default function WpExtensionTable({
  kind,
  items,
  allFilteredCount,
  selected,
  onToggleSelect,
  onToggleSelectAll,
  busy,
  filter,
  onFilterChange,
  autoUpdateAll,
  onToggleAutoUpdateAll,
  onInstallClick,
  onBulkDelete,
  onToggleActive,
  onToggleAutoUpdate,
  onUpdate,
  onRollback,
  onDelete,
  getVulnBadge,
  page = 1,
  totalPages = 1,
  onPageChange,
}: WpSiteExtensionTableProps) {
  const isPlugin = kind === "plugin";
  const plural = isPlugin ? "plugins" : "themes";
  const singular = isPlugin ? "Plugin" : "Theme";
  const title = isPlugin ? "Plugins" : "Themes";

  return (
    <div className="space-y-4">
      <h2 className="text-base font-bold text-dark-50">{title}</h2>

      <div className="flex items-center justify-between flex-wrap gap-3">
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={onInstallClick}
            className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium transition-colors"
          >
            + Install
          </button>
          <button
            type="button"
            disabled={selected.size === 0 || busy}
            onClick={onBulkDelete}
            className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 disabled:opacity-40 rounded text-xs font-medium transition-colors"
          >
            ✕ Remove {selected.size > 0 ? `(${selected.size})` : ""}
          </button>
        </div>

        <div className="flex items-center gap-4 text-xs text-dark-200">
          <div className="flex items-center gap-2">
            <button
              type="button"
              role="switch"
              aria-checked={autoUpdateAll}
              aria-label={`Autoupdate all ${plural}`}
              onClick={onToggleAutoUpdateAll}
              className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors ${
                autoUpdateAll ? "bg-accent-600" : "bg-dark-600"
              }`}
            >
              <span
                className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${
                  autoUpdateAll ? "translate-x-6" : "translate-x-1"
                }`}
              />
            </button>
            <span>Autoupdate all {plural}</span>
          </div>
          <div className="flex items-center gap-1.5 bg-dark-800 border border-dark-600 rounded px-2.5 py-1 text-xs text-dark-200">
            <svg className="w-3.5 h-3.5 text-dark-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M3 4a1 1 0 011-1h16a1 1 0 011 1v2.586a1 1 0 01-.293.707l-6.414 6.414a1 1 0 00-.293.707V17l-4 4v-6.586a1 1 0 00-.293-.707L3.293 7.293A1 1 0 013 6.586V4z" />
            </svg>
            <input
              type="text"
              aria-label={`Filter ${plural}`}
              value={filter}
              onChange={(e) => onFilterChange(e.target.value)}
              placeholder="Filter"
              className="bg-transparent border-none text-xs text-dark-100 placeholder-dark-400 focus:outline-none w-24 sm:w-32"
            />
          </div>
        </div>
      </div>

      <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-x-auto">
        <table className="w-full text-left text-xs">
          <thead className="bg-dark-900 border-b border-dark-600 text-dark-300 font-mono">
            <tr>
              <th className="p-3 w-8">
                <input
                  type="checkbox"
                  aria-label={`Select all ${plural}`}
                  checked={selected.size === allFilteredCount && allFilteredCount > 0}
                  onChange={(e) => onToggleSelectAll(e.target.checked)}
                  className="rounded border-dark-500 bg-dark-800"
                />
              </th>
              <th className="p-3 font-semibold uppercase tracking-wider">Name</th>
              <th className="p-3 font-semibold uppercase tracking-wider w-24">Active</th>
              <th className="p-3 font-semibold uppercase tracking-wider w-28">Autoupdate</th>
              <th className="p-3 font-semibold uppercase tracking-wider w-28" />
              <th className="p-3 w-12 text-right" />
            </tr>
          </thead>
          <tbody className="divide-y divide-dark-700/60 font-sans">
            {items.map((item) => {
              const isActive = item.status === "active";
              const isAuto = item.auto_update === "on";
              const hasUpdate = item.update_available;
              const vuln = getVulnBadge ? getVulnBadge(item) : item.vulnerable ? { count: 0, critical: false, tooltip: "Known vulnerability detected" } : null;
              return (
                <tr key={item.slug || item.name} className="hover:bg-dark-700/20 transition-colors">
                  <td className="p-3">
                    <input
                      type="checkbox"
                      aria-label={`Select ${item.title || item.name}`}
                      checked={selected.has(item.name)}
                      onChange={(e) => onToggleSelect(item.name, e.target.checked)}
                      className="rounded border-dark-500 bg-dark-800"
                    />
                  </td>
                  <td className="p-3">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="font-medium text-dark-100">
                        {item.title || item.name} {item.version}
                      </span>
                      <span className="text-dark-400 hover:text-dark-200 cursor-pointer" title={`${singular} Slug: ${item.slug || item.name}`}>
                        ⓘ
                      </span>
                      {vuln ? (
                        vuln.critical ? (
                          <span className="inline-flex items-center gap-1 text-[11px] font-medium text-danger-400" title={vuln.tooltip}>
                            <span className="w-2.5 h-2.5 rounded-full bg-danger-500 inline-block shrink-0" />
                            Vulnerable{vuln.count > 0 ? ` (${vuln.count})` : ""}
                          </span>
                        ) : (
                          <span className="inline-flex items-center gap-1 text-[11px] font-medium text-warn-400" title={vuln.tooltip}>
                            <svg className="w-3.5 h-3.5 text-warn-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
                            </svg>
                            Vulnerable{vuln.count > 0 ? ` (${vuln.count})` : ""}
                          </span>
                        )
                      ) : null}
                    </div>
                  </td>
                  <td className="p-3">
                    <button
                      type="button"
                      role="switch"
                      aria-checked={isActive}
                      aria-label={`${isActive ? "Deactivate" : "Activate"} ${item.title || item.name}`}
                      onClick={() => onToggleActive(item)}
                      disabled={busy}
                      className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors ${
                        isActive ? "bg-accent-600" : "bg-dark-600"
                      }`}
                    >
                      <span
                        className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${
                          isActive ? "translate-x-6" : "translate-x-1"
                        }`}
                      />
                    </button>
                  </td>
                  <td className="p-3">
                    <button
                      type="button"
                      role="switch"
                      aria-checked={isAuto}
                      aria-label={`Toggle auto-update for ${item.title || item.name}`}
                      onClick={() => onToggleAutoUpdate(item)}
                      disabled={busy}
                      className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors ${
                        isAuto ? "bg-accent-600" : "bg-dark-600"
                      }`}
                    >
                      <span
                        className={`inline-block h-4 w-4 rounded-full bg-white transition-transform ${
                          isAuto ? "translate-x-6" : "translate-x-1"
                        }`}
                      />
                    </button>
                  </td>
                  <td className="p-3">
                    <div className="flex items-center gap-2">
                      {hasUpdate ? (
                        <button
                          type="button"
                          onClick={() => onUpdate(item)}
                          disabled={busy}
                          className="text-accent-400 hover:underline font-medium text-xs"
                        >
                          Update{item.latest_version ? ` → ${item.latest_version}` : ""}
                        </button>
                      ) : null}
                      <button
                        type="button"
                        onClick={() => onRollback(item)}
                        disabled={busy}
                        className="text-dark-400 hover:text-dark-100 text-[11px] font-mono"
                        title={`Switch or roll back ${singular.toLowerCase()} to a specific WordPress.org version`}
                      >
                        Rollback
                      </button>
                    </div>
                  </td>
                  <td className="p-3 text-right">
                    <button
                      type="button"
                      onClick={() => onDelete(item)}
                      disabled={!isPlugin && isActive}
                      aria-label={`Delete ${item.title || item.name}`}
                      className="text-dark-400 hover:text-danger-400 disabled:opacity-30 p-1 transition-colors"
                      title={!isPlugin && isActive ? "Cannot delete active theme" : `Delete ${singular.toLowerCase()}`}
                    >
                      <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="m14.74 9-.346 9m-4.788 0L9.26 9m9.968-3.21c.342.052.682.107 1.022.166m-1.022-.165L18.16 19.673a2.25 2.25 0 0 1-2.244 2.077H8.084a2.25 2.25 0 0 1-2.244-2.077L4.772 5.79m14.456 0a48.108 48.108 0 0 0-3.478-.397m-12 .562c.34-.059.68-.114 1.022-.165m0 0a48.11 48.11 0 0 1 3.478-.397m7.5 0v-.916c0-1.18-.91-2.164-2.09-2.201a51.964 51.964 0 0 0-3.32 0c-1.18.037-2.09 1.022-2.09 2.201v.916m7.5 0a48.667 48.667 0 0 0-7.5 0" />
                      </svg>
                    </button>
                  </td>
                </tr>
              );
            })}
            {allFilteredCount === 0 && (
              <tr>
                <td colSpan={6} className="p-6 text-center text-dark-300">
                  {filter ? `No matching ${plural} found` : `No WordPress ${plural} installed`}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>

      {totalPages > 1 && onPageChange && (
        <div className="flex items-center gap-2 text-xs text-dark-300 pt-2">
          <button
            type="button"
            disabled={page <= 1}
            onClick={() => onPageChange(Math.max(1, page - 1))}
            className="p-1 text-dark-300 hover:text-dark-100 disabled:opacity-40"
            title="Previous page"
            aria-label="Previous page"
          >
            ←
          </button>
          <span className="px-2.5 py-0.5 bg-dark-800 border border-dark-600 rounded text-dark-100 font-mono">
            {page}
          </span>
          <button
            type="button"
            disabled={page >= totalPages}
            onClick={() => onPageChange(Math.min(totalPages, page + 1))}
            className="p-1 text-dark-300 hover:text-dark-100 disabled:opacity-40"
            title="Next page"
            aria-label="Next page"
          >
            →
          </button>
          <span className="text-dark-400 ml-1">of {totalPages}</span>
        </div>
      )}
    </div>
  );
}
