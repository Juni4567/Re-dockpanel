import { useState, useEffect, useCallback, useMemo } from "react";
import { api } from "../api";
import { showGlobalNotification } from "../context/NotificationContext";
import { openExternalUrl } from "../utils/desktop";
import { MetricInfoTip } from "./FieldHelp";
import ConfirmDialog from "./ConfirmDialog";
import Modal from "./Modal";
import ProvisionLog from "./ProvisionLog";

const WEB_UI_SERVICE_IDS = new Set(["meilisearch", "minio", "mailpit", "phpmyadmin"]);

export interface ComponentUpdateItem {
  id: string;
  name: string;
  category: string;
  description?: string;
  installed: boolean;
  installed_version: string | null;
  latest_version: string | null;
  update_available: boolean;
  updatable: boolean;
  detail: string;
  release_url?: string | null;
  note?: string | null;
  size_mb?: number | null;
  requires?: string[];
  is_service?: boolean;
  running?: boolean;
  port?: number | null;
  ui_port?: number | null;
  removable?: boolean;
  in_use_reason?: string | null;
}

export interface ComponentUpdatesSnapshot {
  checked_at: string;
  source: string;
  updates_available: number;
  mail_catcher_port?: number | null;
  components: ComponentUpdateItem[];
}

export interface ActiveModuleJob {
  id: string;
  name: string;
  action: "install" | "update" | "reinstall";
  installId: string;
}

export type ModuleCategoryKey =
  | "all"
  | "runtimes"
  | "databases"
  | "caching"
  | "devtools"
  | "security";

const CATEGORY_TABS: { key: ModuleCategoryKey; label: string }[] = [
  { key: "all", label: "All" },
  { key: "runtimes", label: "Runtimes" },
  { key: "databases", label: "Databases" },
  { key: "caching", label: "Caching & Search" },
  { key: "devtools", label: "Dev Tools" },
  { key: "security", label: "Security & Tunnels" },
];

export function normalizeModuleCategory(raw: string): Exclude<ModuleCategoryKey, "all"> {
  switch (raw) {
    case "runtimes":
    case "runtime":
      return "runtimes";
    case "databases":
    case "database":
      return "databases";
    case "caching":
    case "service":
      return "caching";
    case "security":
      return "security";
    default:
      return "devtools";
  }
}

export function ComponentsUpdateView({
  snapshot,
  loading,
  refreshing,
  updatingId,
  serviceBusyId = null,
  initialCategory = "all",
  initialSearch = "",
  activeJob = null,
  jobDone = false,
  cancellingJob = false,
  onRefresh,
  onUpdate,
  onUninstall,
  onServiceAction,
  onCancelJob,
  onCloseJobModal,
  onJobComplete,
}: {
  snapshot: ComponentUpdatesSnapshot | null;
  loading: boolean;
  refreshing: boolean;
  updatingId: string | null;
  serviceBusyId?: string | null;
  initialCategory?: ModuleCategoryKey;
  initialSearch?: string;
  activeJob?: ActiveModuleJob | null;
  jobDone?: boolean;
  cancellingJob?: boolean;
  onRefresh: () => void;
  onUpdate: (id: string, name: string, action?: "install" | "update" | "reinstall") => void;
  onUninstall?: (comp: ComponentUpdateItem) => void;
  onServiceAction?: (id: string, name: string, action: "start" | "stop" | "restart") => void;
  onCancelJob?: () => void;
  onCloseJobModal?: () => void;
  onJobComplete?: (ok?: boolean, errorDetail?: string) => void;
}) {
  const [selectedCategory, setSelectedCategory] = useState<ModuleCategoryKey>(initialCategory);
  const [searchQuery, setSearchQuery] = useState(initialSearch);

  const items = snapshot?.components ?? [];
  const updatesCount = snapshot?.updates_available ?? 0;

  const hasInstalledPhp = useMemo(
    () => items.some((c) => c.id.startsWith("php:") && c.installed),
    [items],
  );

  const categoryCounts = useMemo(() => {
    const counts: Record<ModuleCategoryKey, number> = {
      all: items.length,
      runtimes: 0,
      databases: 0,
      caching: 0,
      devtools: 0,
      security: 0,
    };
    for (const c of items) {
      const cat = normalizeModuleCategory(c.category);
      counts[cat] += 1;
    }
    return counts;
  }, [items]);

  const filteredItems = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return items.filter((comp) => {
      if (selectedCategory !== "all" && normalizeModuleCategory(comp.category) !== selectedCategory) {
        return false;
      }
      if (!q) return true;
      const haystack = `${comp.id} ${comp.name} ${comp.description || ""} ${comp.detail} ${comp.category}`.toLowerCase();
      return haystack.includes(q);
    });
  }, [items, selectedCategory, searchQuery]);

  if (loading && !snapshot) {
    return (
      <div className="bg-dark-800/80 rounded-xl border border-dark-600 p-5 space-y-3 animate-pulse">
        <div className="h-4 bg-dark-700 rounded w-56" />
        <div className="h-12 bg-dark-700 rounded" />
        <div className="h-12 bg-dark-700 rounded" />
        <div className="h-12 bg-dark-700 rounded" />
      </div>
    );
  }

  const modalActionTitle = activeJob
    ? `${activeJob.action === "install" ? "Installing" : activeJob.action === "update" ? "Updating" : "Reinstalling"} ${activeJob.name}`
    : "";

  return (
    <div className="bg-dark-800/80 rounded-xl border border-dark-600/80 overflow-hidden">
      <div className="px-5 py-4 border-b border-dark-700 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2 flex-wrap">
            <h2 className="text-xs font-semibold text-dark-100 uppercase font-mono tracking-wider">
              Modules &amp; Runtimes
            </h2>
            <MetricInfoTip
              label="Unified Modules & Runtimes"
              description="Install, update, repair, start/stop, or remove PHP runtimes, databases, caching, developer tools, and security binaries with SHA-256 verification and live SSE progress."
              items={[
                "Results cache locally for 24 hours; click Check for Updates to fetch live upstream releases.",
                "Updating an active PHP branch preserves your custom php.ini settings.",
              ]}
            />
            {updatesCount > 0 && (
              <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-rust-500/15 border border-rust-500/30 text-rust-300">
                {updatesCount} update{updatesCount === 1 ? "" : "s"} available
              </span>
            )}
          </div>
          <p className="text-xs text-dark-400 mt-1">
            {snapshot?.checked_at
              ? `Last checked ${new Date(snapshot.checked_at).toLocaleString()} (${snapshot.source})`
              : "Manage local runtimes, databases, search, storage, mail, and developer tools."}
          </p>
        </div>

        <button
          type="button"
          disabled={refreshing || updatingId !== null}
          onClick={onRefresh}
          className="px-3.5 py-2 rounded-lg bg-rust-500 hover:bg-rust-600 text-white text-xs font-semibold transition-colors disabled:opacity-50 inline-flex items-center gap-1.5 shrink-0"
        >
          <svg
            className={`w-3.5 h-3.5 ${refreshing ? "animate-spin" : ""}`}
            fill="none"
            viewBox="0 0 24 24"
            stroke="currentColor"
            strokeWidth={2}
          >
            <path
              strokeLinecap="round"
              strokeLinejoin="round"
              d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15"
            />
          </svg>
          {refreshing ? "Checking Upstream..." : "Check for Updates"}
        </button>
      </div>

      {/* Category Filter Tabs + Search Input */}
      <div className="px-5 py-3 border-b border-dark-700/80 bg-dark-900/40 flex flex-col lg:flex-row lg:items-center justify-between gap-3">
        <div className="flex items-center gap-1.5 flex-wrap" role="tablist" aria-label="Module categories">
          {CATEGORY_TABS.map((cat) => {
            const active = selectedCategory === cat.key;
            return (
              <button
                key={cat.key}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => setSelectedCategory(cat.key)}
                className={`px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors inline-flex items-center gap-1.5 ${
                  active
                    ? "bg-rust-500/15 text-rust-300 border border-rust-500/30"
                    : "bg-dark-800/80 text-dark-300 border border-dark-700 hover:bg-dark-700/60 hover:text-dark-100"
                }`}
              >
                <span>{cat.label}</span>
                <span className="text-[10px] font-mono px-1.5 py-0.2 rounded bg-dark-900/80 text-dark-400">
                  {categoryCounts[cat.key]}
                </span>
              </button>
            );
          })}
        </div>

        <div className="relative w-full lg:w-64 shrink-0">
          <input
            type="search"
            aria-label="Search modules"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            placeholder="Filter modules..."
            className="w-full px-3 py-1.5 bg-dark-900 border border-dark-600 rounded-lg text-xs text-dark-100 placeholder-dark-400 focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none"
          />
        </div>
      </div>

      {filteredItems.length === 0 ? (
        <div className="px-5 py-10 text-center text-xs text-dark-400">
          No modules match the current filter.
        </div>
      ) : (
        <div className="divide-y divide-dark-700/70">
          {filteredItems.map((comp) => {
            const busy = updatingId === comp.id;
            const svcBusy = serviceBusyId === comp.id;
            const anyBusy = updatingId !== null || svcBusy;
            const requires = comp.requires ?? [];
            const missingDeps = requires.filter((req) =>
              req === "php"
                ? !hasInstalledPhp
                : !items.some((c) => c.id === req && c.installed),
            );
            const depBlocked = !comp.installed && missingDeps.length > 0;
            const canUninstall =
              comp.installed && comp.removable !== false && !comp.in_use_reason;

            return (
              <div
                key={comp.id}
                className="px-5 py-3.5 flex flex-col md:flex-row md:items-center justify-between gap-3 hover:bg-dark-800/50 transition-colors"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-dark-50">{comp.name}</span>
                    <span className="px-1.5 py-0.5 rounded bg-dark-900 border border-dark-700 text-[10px] font-mono uppercase text-dark-400">
                      {normalizeModuleCategory(comp.category)}
                    </span>

                    {comp.is_service && comp.installed && (
                      <span
                        className={`px-2 py-0.5 rounded-full text-[11px] font-mono border ${
                          comp.running
                            ? "bg-rust-500/15 border-rust-500/30 text-rust-300"
                            : "bg-dark-700/80 border-dark-600 text-dark-300"
                        }`}
                      >
                        {comp.running ? "Running" : "Stopped"}
                      </span>
                    )}

                    {comp.is_service && comp.running && comp.port && (
                      <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-accent-500/15 border border-accent-500/30 text-accent-300">
                        :{comp.port}
                      </span>
                    )}

                    {comp.id === "mariadb" && comp.installed && !comp.updatable ? (
                      <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-dark-700/80 text-dark-300">
                        Installed (manual upgrade)
                      </span>
                    ) : comp.update_available ? (
                      <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-rust-500/15 border border-rust-500/30 text-rust-300">
                        Update Available
                      </span>
                    ) : comp.installed ? (
                      <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-dark-700/80 text-dark-300">
                        Installed
                      </span>
                    ) : (
                      <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-dark-900 border border-dark-700 text-dark-400">
                        Not Installed
                      </span>
                    )}

                    {typeof comp.size_mb === "number" && (
                      <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-dark-900 border border-dark-700 text-dark-400">
                        ~{comp.size_mb} MB
                      </span>
                    )}

                    {requires.length > 0 && (
                      <span
                        className={`px-2 py-0.5 rounded-full text-[11px] font-mono border ${
                          missingDeps.length > 0
                            ? "bg-warn-500/15 border-warn-500/30 text-warn-300"
                            : "bg-dark-900 border-dark-700 text-dark-400"
                        }`}
                      >
                        Requires: {requires.map((r) => r.toUpperCase()).join(", ")}
                      </span>
                    )}

                    {comp.note && (
                      <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-warn-500/15 border border-warn-500/30 text-warn-300">
                        {comp.note}
                      </span>
                    )}
                  </div>

                  <p className="text-xs text-dark-400 mt-0.5">
                    {comp.description || comp.detail}
                  </p>
                  {comp.description && comp.detail !== comp.description && (
                    <p className="text-[11px] text-dark-300 mt-0.5">{comp.detail}</p>
                  )}
                  {comp.id === "mailpit" &&
                    (snapshot?.mail_catcher_port === 1025 || comp.note?.includes("1025")) && (
                      <p className="text-[11px] text-dark-400 mt-0.5">
                        Built-in Mail Catcher is running on :1025 — Mailpit defaults to SMTP :1026.
                      </p>
                    )}
                  {depBlocked && (
                    <p className="text-[11px] text-warn-400 mt-0.5">
                      Install PHP first before installing {comp.name}.
                    </p>
                  )}
                </div>

                <div className="flex items-center gap-2.5 shrink-0 flex-wrap justify-end">
                  <div className="text-right font-mono text-xs mr-1">
                    {comp.installed_version && comp.latest_version && comp.update_available ? (
                      <div className="text-rust-300">
                        v{comp.installed_version} → v{comp.latest_version}
                      </div>
                    ) : (
                      <>
                        <div className="text-dark-200">
                          {comp.installed_version ? `v${comp.installed_version}` : "—"}
                        </div>
                        {comp.latest_version && (
                          <div className="text-[11px] text-dark-400">
                            Latest: v{comp.latest_version}
                          </div>
                        )}
                      </>
                    )}
                  </div>

                  {comp.is_service &&
                    comp.running &&
                    WEB_UI_SERVICE_IDS.has(comp.id) &&
                    (comp.ui_port ?? comp.port) && (
                      <a
                        href={`http://127.0.0.1:${comp.ui_port ?? comp.port}`}
                        target="_blank"
                        rel="noopener noreferrer"
                        onClick={(e) => {
                          e.preventDefault();
                          void openExternalUrl(`http://127.0.0.1:${comp.ui_port ?? comp.port}`);
                        }}
                        className="px-2.5 py-1.5 rounded-lg text-xs font-medium bg-accent-500/15 hover:bg-accent-500/25 border border-accent-500/30 text-accent-300 transition-colors"
                      >
                        Open
                      </a>
                    )}

                  {comp.is_service && comp.installed && onServiceAction && (
                    <div className="flex items-center gap-1.5">
                      {!comp.running ? (
                        <button
                          type="button"
                          disabled={anyBusy}
                          onClick={() => onServiceAction(comp.id, comp.name, "start")}
                          className="px-2.5 py-1.5 rounded-lg text-xs font-medium bg-rust-500/15 hover:bg-rust-500/25 border border-rust-500/30 text-rust-300 transition-colors disabled:opacity-50"
                        >
                          {svcBusy ? "Starting..." : "Start"}
                        </button>
                      ) : (
                        <>
                          <button
                            type="button"
                            disabled={anyBusy}
                            onClick={() => onServiceAction(comp.id, comp.name, "restart")}
                            className="px-2.5 py-1.5 rounded-lg text-xs font-medium bg-dark-700 hover:bg-dark-600 text-dark-200 transition-colors disabled:opacity-50"
                          >
                            Restart
                          </button>
                          <button
                            type="button"
                            disabled={anyBusy}
                            onClick={() => onServiceAction(comp.id, comp.name, "stop")}
                            className="px-2.5 py-1.5 rounded-lg text-xs font-medium bg-warn-500/15 hover:bg-warn-500/25 border border-warn-500/30 text-warn-300 transition-colors disabled:opacity-50"
                          >
                            Stop
                          </button>
                        </>
                      )}
                    </div>
                  )}

                  {comp.updatable && (
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        disabled={anyBusy || depBlocked}
                        title={depBlocked ? "Install PHP first" : undefined}
                        onClick={() =>
                          onUpdate(
                            comp.id,
                            comp.name,
                            comp.update_available
                              ? "update"
                              : !comp.installed
                                ? "install"
                                : "reinstall",
                          )
                        }
                        className={`px-3 py-1.5 rounded-lg text-xs font-semibold transition-colors disabled:opacity-50 ${
                          comp.update_available
                            ? "bg-rust-500 hover:bg-rust-600 text-white"
                            : !comp.installed
                              ? "bg-rust-500/15 hover:bg-rust-500/25 border border-rust-500/30 text-rust-300"
                              : "bg-dark-700 hover:bg-dark-600 text-dark-200"
                        }`}
                      >
                        {busy
                          ? "Working..."
                          : comp.update_available
                            ? "Update"
                            : !comp.installed
                              ? "Install"
                              : "Reinstall"}
                      </button>

                      {comp.installed && comp.update_available && (
                        <button
                          type="button"
                          disabled={anyBusy}
                          title={`Reinstall / Repair ${comp.name}`}
                          onClick={() => onUpdate(comp.id, comp.name, "reinstall")}
                          className="px-2.5 py-1.5 rounded-lg text-xs font-medium bg-dark-700 hover:bg-dark-600 text-dark-200 transition-colors disabled:opacity-50"
                        >
                          Reinstall
                        </button>
                      )}
                    </div>
                  )}

                  {comp.installed && onUninstall && (
                    <button
                      type="button"
                      disabled={anyBusy || !canUninstall}
                      title={
                        comp.in_use_reason ||
                        (comp.removable === false
                          ? "Managed externally or required by active site"
                          : `Uninstall ${comp.name}`)
                      }
                      onClick={() => onUninstall(comp)}
                      className="px-2.5 py-1.5 rounded-lg text-xs font-medium bg-danger-500/15 hover:bg-danger-500/25 border border-danger-500/30 text-danger-300 transition-colors disabled:opacity-40"
                    >
                      Uninstall
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}

      {activeJob && (
        <Modal
          isOpen={true}
          onClose={() => onCloseJobModal?.()}
          title={modalActionTitle}
          subtitle="Live module operation stream (SHA-256 verified)"
          size="2xl"
          preventClose={!jobDone}
          footer={
            !jobDone ? (
              <button
                type="button"
                disabled={cancellingJob}
                onClick={() => onCancelJob?.()}
                className="px-4 py-2 rounded-lg text-xs font-semibold bg-danger-500/15 hover:bg-danger-500/25 border border-danger-500/30 text-danger-300 transition-colors disabled:opacity-50"
              >
                {cancellingJob ? "Cancelling..." : "Cancel"}
              </button>
            ) : (
              <button
                type="button"
                onClick={() => onCloseJobModal?.()}
                className="px-4 py-2 rounded-lg text-xs font-semibold bg-dark-700 hover:bg-dark-600 text-dark-100 transition-colors"
              >
                Close
              </button>
            )
          }
        >
          <ProvisionLog
            sseUrl={`/api/services/install/${activeJob.installId}/log`}
            title={modalActionTitle}
            defaultShowLogs={true}
            onComplete={onJobComplete}
          />
        </Modal>
      )}
    </div>
  );
}

export default function ComponentsUpdatePanel() {
  const [snapshot, setSnapshot] = useState<ComponentUpdatesSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [updatingId, setUpdatingId] = useState<string | null>(null);
  const [serviceBusyId, setServiceBusyId] = useState<string | null>(null);
  const [activeJob, setActiveJob] = useState<ActiveModuleJob | null>(null);
  const [jobDone, setJobDone] = useState(false);
  const [cancellingJob, setCancellingJob] = useState(false);
  const [pendingUninstall, setPendingUninstall] = useState<ComponentUpdateItem | null>(null);

  const load = useCallback(async (forceRefresh = false) => {
    if (forceRefresh) setRefreshing(true);
    else setLoading(true);
    try {
      const res = await api.get<ComponentUpdatesSnapshot>(
        forceRefresh ? "/desktop/modules?refresh=true" : "/desktop/modules",
        { skipCache: true },
      );
      setSnapshot(res);
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof Error ? e.message : "Could not check modules & updates",
        "Module Status Check Failed",
      );
    } finally {
      setLoading(false);
      setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  const handleModuleAction = async (
    id: string,
    name: string,
    action: "install" | "update" | "reinstall" = "update",
  ) => {
    setUpdatingId(id);
    setJobDone(false);
    setCancellingJob(false);
    try {
      const endpoint =
        action === "update"
          ? `/desktop/modules/${encodeURIComponent(id)}/update`
          : action === "reinstall"
            ? `/desktop/modules/${encodeURIComponent(id)}/install?force=1`
            : `/desktop/modules/${encodeURIComponent(id)}/install`;
      const res = await api.post<{ install_id?: string }>(endpoint, {});
      if (res?.install_id) {
        setActiveJob({ id, name, action, installId: res.install_id });
      } else {
        setUpdatingId(null);
        await load(false);
      }
    } catch (e) {
      setUpdatingId(null);
      showGlobalNotification(
        "error",
        e instanceof Error ? e.message : `Failed to ${action} ${name}`,
        "Module Operation Failed",
      );
    }
  };

  const handleCancelJob = async () => {
    if (!activeJob || jobDone) return;
    setCancellingJob(true);
    try {
      await api.post(`/desktop/modules/install/${encodeURIComponent(activeJob.installId)}/cancel`, {});
    } catch (e) {
      setCancellingJob(false);
      showGlobalNotification(
        "warn",
        e instanceof Error ? e.message : "Could not cancel operation",
      );
    }
  };

  const handleJobComplete = async () => {
    setJobDone(true);
    setCancellingJob(false);
    setUpdatingId(null);
    await load(false);
  };

  const handleCloseJobModal = () => {
    if (!jobDone) return;
    setActiveJob(null);
    setJobDone(false);
  };

  const handleConfirmUninstall = async () => {
    if (!pendingUninstall) return;
    const target = pendingUninstall;
    setPendingUninstall(null);
    setUpdatingId(target.id);
    try {
      const res = await api.delete<{ message?: string }>(
        `/desktop/modules/${encodeURIComponent(target.id)}`,
      );
      showGlobalNotification(
        "success",
        res?.message || `${target.name} removed`,
        "Module Uninstalled",
      );
      await load(false);
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof Error ? e.message : `Failed to uninstall ${target.name}`,
        "Uninstall Failed",
      );
    } finally {
      setUpdatingId(null);
    }
  };

  const handleServiceAction = async (
    id: string,
    name: string,
    action: "start" | "stop" | "restart",
  ) => {
    setServiceBusyId(id);
    try {
      await api.post(`/desktop/modules/${encodeURIComponent(id)}/${action}`, {});
      showGlobalNotification("success", `${name} ${action}ed`, "Service Updated");
      await load(false);
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof Error ? e.message : `Failed to ${action} ${name}`,
        "Service Action Failed",
      );
    } finally {
      setServiceBusyId(null);
    }
  };

  return (
    <>
      <ComponentsUpdateView
        snapshot={snapshot}
        loading={loading}
        refreshing={refreshing}
        updatingId={updatingId}
        serviceBusyId={serviceBusyId}
        activeJob={activeJob}
        jobDone={jobDone}
        cancellingJob={cancellingJob}
        onRefresh={() => void load(true)}
        onUpdate={(id, name, action) => void handleModuleAction(id, name, action)}
        onUninstall={(comp) => setPendingUninstall(comp)}
        onServiceAction={(id, name, action) => void handleServiceAction(id, name, action)}
        onCancelJob={() => void handleCancelJob()}
        onCloseJobModal={handleCloseJobModal}
        onJobComplete={() => void handleJobComplete()}
      />

      {pendingUninstall && (
        <ConfirmDialog
          title={`Uninstall ${pendingUninstall.name}?`}
          label={`Remove ${pendingUninstall.name} binaries from DockPanel Desktop.`}
          consequences={
            pendingUninstall.id === "mariadb"
              ? [
                  "MariaDB server will be stopped before removing binaries.",
                  "Your databases inside .dockpanel-db are preserved untouched.",
                ]
              : pendingUninstall.id === "postgres" ||
                  pendingUninstall.id === "meilisearch" ||
                  pendingUninstall.id === "minio"
                ? [
                    `${pendingUninstall.name} service will be stopped before removing binaries.`,
                    "Your data in module-data is preserved across updates and uninstalls.",
                  ]
                : [
                    "Managed binaries and CLI shims for this module will be removed.",
                    "You can reinstall it anytime from Modules & Runtimes.",
                  ]
          }
          confirmLabel="Uninstall"
          tone="danger"
          onConfirm={() => void handleConfirmUninstall()}
          onCancel={() => setPendingUninstall(null)}
        />
      )}
    </>
  );
}
