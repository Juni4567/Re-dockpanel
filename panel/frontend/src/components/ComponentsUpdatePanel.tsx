import { useState, useEffect, useCallback } from "react";
import { api } from "../api";
import { showGlobalNotification } from "../context/NotificationContext";
import { MetricInfoTip } from "./FieldHelp";

export interface ComponentUpdateItem {
  id: string;
  name: string;
  category: string;
  installed: boolean;
  installed_version: string | null;
  latest_version: string | null;
  update_available: boolean;
  updatable: boolean;
  detail: string;
  release_url?: string | null;
  note?: string | null;
}

export interface ComponentUpdatesSnapshot {
  checked_at: string;
  source: string;
  updates_available: number;
  components: ComponentUpdateItem[];
}

export function ComponentsUpdateView({
  snapshot,
  loading,
  refreshing,
  updatingId,
  onRefresh,
  onUpdate,
}: {
  snapshot: ComponentUpdatesSnapshot | null;
  loading: boolean;
  refreshing: boolean;
  updatingId: string | null;
  onRefresh: () => void;
  onUpdate: (id: string, name: string) => void;
}) {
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

  const items = snapshot?.components ?? [];
  const updatesCount = snapshot?.updates_available ?? 0;

  return (
    <div className="bg-dark-800/80 rounded-xl border border-dark-600/80 overflow-hidden">
      <div className="px-5 py-4 border-b border-dark-700 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2">
            <h2 className="text-xs font-semibold text-dark-100 uppercase font-mono tracking-wider">
              Managed Runtimes &amp; Components
            </h2>
            <MetricInfoTip
              label="Dynamic Component Updates"
              description="Checks official upstream registries (windows.php.net, MariaDB, GitHub Releases, Composer) so you can install newer PHP releases and update tools anytime without waiting for a full DockPanel release."
              items={[
                "Results cache locally for 24 hours; click Check for Updates to fetch live upstream releases.",
                "Updating an active PHP branch preserves your custom php.ini settings.",
              ]}
            />
            {updatesCount > 0 && (
              <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-emerald-500/15 border border-emerald-500/30 text-emerald-300">
                {updatesCount} update{updatesCount === 1 ? "" : "s"} available
              </span>
            )}
          </div>
          <p className="text-xs text-dark-400 mt-1">
            {snapshot?.checked_at
              ? `Last checked ${new Date(snapshot.checked_at).toLocaleString()} (${snapshot.source})`
              : "Check upstream releases for PHP, MariaDB, Redis, WP-CLI, Composer, mkcert, cloudflared, and Adminer."}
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

      <div className="divide-y divide-dark-700/70">
        {items.map((comp) => {
          const busy = updatingId === comp.id;
          return (
            <div
              key={comp.id}
              className="px-5 py-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3 hover:bg-dark-800/50 transition-colors"
            >
              <div className="min-w-0">
                <div className="flex items-center gap-2 flex-wrap">
                  <span className="text-sm font-semibold text-dark-50">{comp.name}</span>
                  <span className="px-1.5 py-0.5 rounded bg-dark-900 border border-dark-700 text-[10px] font-mono uppercase text-dark-400">
                    {comp.category}
                  </span>
                  {comp.id === "mariadb" && comp.installed && !comp.updatable ? (
                    <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-dark-700/80 text-dark-300">
                      Installed (manual upgrade)
                    </span>
                  ) : comp.update_available ? (
                    <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-emerald-500/15 border border-emerald-500/30 text-emerald-300">
                      Update Available
                    </span>
                  ) : comp.installed ? (
                    <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-dark-700/80 text-dark-300">
                      Up to date
                    </span>
                  ) : (
                    <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-dark-900 border border-dark-700 text-dark-400">
                      Not installed
                    </span>
                  )}
                  {comp.note && (
                    <span className="px-2 py-0.5 rounded-full text-[11px] font-mono bg-amber-500/15 border border-amber-500/30 text-amber-300">
                      {comp.note}
                    </span>
                  )}
                </div>
                <p className="text-xs text-dark-400 mt-0.5">{comp.detail}</p>
              </div>

              <div className="flex items-center gap-3 shrink-0">
                <div className="text-right font-mono text-xs">
                  <div className="text-dark-200">
                    {comp.installed_version ? `v${comp.installed_version}` : "—"}
                  </div>
                  {comp.latest_version && (
                    <div className="text-[11px] text-dark-400">
                      Latest: v{comp.latest_version}
                    </div>
                  )}
                </div>

                {comp.updatable && (
                  <button
                    type="button"
                    disabled={updatingId !== null}
                    onClick={() => onUpdate(comp.id, comp.name)}
                    className={`px-3 py-1.5 rounded-lg text-xs font-semibold transition-colors disabled:opacity-50 ${
                      comp.update_available
                        ? "bg-emerald-600 hover:bg-emerald-500 text-white"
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
                )}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export default function ComponentsUpdatePanel() {
  const [snapshot, setSnapshot] = useState<ComponentUpdatesSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [updatingId, setUpdatingId] = useState<string | null>(null);

  const load = useCallback(async (forceRefresh = false) => {
    if (forceRefresh) setRefreshing(true);
    else setLoading(true);
    try {
      const res = await api.get<ComponentUpdatesSnapshot>(
        forceRefresh ? "/desktop/components/updates?refresh=true" : "/desktop/components/updates"
      );
      setSnapshot(res);
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof Error ? e.message : "Could not check component updates",
        "Component Update Check Failed"
      );
    } finally {
      setLoading(false);
      setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  const handleUpdate = async (id: string, name: string) => {
    setUpdatingId(id);
    try {
      const res = await api.post<{ message?: string; snapshot?: ComponentUpdatesSnapshot }>(
        `/desktop/components/${encodeURIComponent(id)}/update`,
        {}
      );
      if (res?.snapshot) setSnapshot(res.snapshot);
      showGlobalNotification("success", res?.message || `${name} updated`, "Component Updated");
    } catch (e) {
      showGlobalNotification(
        "error",
        e instanceof Error ? e.message : `Failed to update ${name}`,
        "Component Update Failed"
      );
    } finally {
      setUpdatingId(null);
    }
  };

  return (
    <ComponentsUpdateView
      snapshot={snapshot}
      loading={loading}
      refreshing={refreshing}
      updatingId={updatingId}
      onRefresh={() => void load(true)}
      onUpdate={(id, name) => void handleUpdate(id, name)}
    />
  );
}
