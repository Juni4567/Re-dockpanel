import { useState, useEffect, useCallback, useRef } from "react";
import { Link } from "react-router-dom";
import { api } from "../api";
import { isDesktopApp } from "../utils/desktop";
import { showGlobalNotification, buildAlertDetails } from "../context/NotificationContext";
import { MetricInfoTip } from "./FieldHelp";

export interface SystemServiceItem {
  id: string;
  name: string;
  status: "ready" | "starting" | "stopped" | "not_installed" | "standby" | "error" | string;
  detail: string;
  port?: number | null;
  versions?: string[];
  active_workers?: number;
  active_sites?: number;
}

export interface ServicesStatusPayload {
  ready: boolean;
  initializing: boolean;
  uptime_secs?: number;
  summary: string;
  services: SystemServiceItem[];
}

function statusIndicator(status: string): {
  dot: string;
  chip: string;
  label: string;
} {
  switch (status) {
    case "ready":
      return {
        dot: "bg-emerald-400",
        chip: "text-dark-200 hover:text-dark-50 hover:bg-dark-800/90 border-dark-700/80",
        label: "Ready",
      };
    case "starting":
      return {
        dot: "bg-amber-400 animate-ping",
        chip: "text-amber-200 bg-amber-500/10 border-amber-500/30",
        label: "Starting...",
      };
    case "error":
      return {
        dot: "bg-danger-400",
        chip: "text-danger-300 bg-danger-500/10 border-danger-500/30",
        label: "Error",
      };
    case "stopped":
      return {
        dot: "bg-warn-400",
        chip: "text-warn-300 bg-warn-500/10 border-warn-500/30",
        label: "Stopped",
      };
    case "standby":
      return {
        dot: "bg-dark-400",
        chip: "text-dark-300 border-dark-700/70",
        label: "Standby",
      };
    case "not_installed":
    default:
      return {
        dot: "bg-dark-500",
        chip: "text-dark-400 border-dark-700/60",
        label: "Not Installed",
      };
  }
}

function serviceRoute(id: string): string | null {
  switch (id) {
    case "mariadb":
      return "/databases";
    case "php":
      return "/sites";
    case "mail_catcher":
      return "/mail";
    case "redis":
      return "/settings?tab=services";
    default:
      return null;
  }
}

export function ServiceReadinessView({
  data,
  collapsed,
  startingMariaDb,
  defaultPopoverOpen = false,
  onToggleCollapse,
  onStartMariaDb,
  onRefresh,
}: {
  data: ServicesStatusPayload;
  collapsed: boolean;
  startingMariaDb?: boolean;
  defaultPopoverOpen?: boolean;
  onToggleCollapse: () => void;
  onStartMariaDb?: () => void;
  onRefresh?: () => void;
}) {
  const [popoverOpen, setPopoverOpen] = useState(defaultPopoverOpen);
  const popoverRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!popoverOpen) return;
    const onDown = (e: MouseEvent) => {
      if (!popoverRef.current?.contains(e.target as Node)) setPopoverOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPopoverOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [popoverOpen]);

  const mdb = data.services.find((s) => s.id === "mariadb");
  const needsMariaDbStart = Boolean(mdb && (mdb.status === "stopped" || mdb.status === "error"));
  const readyCount = data.services.filter((s) => s.status === "ready").length;
  const totalCount = data.services.length;
  const hasAttention =
    data.initializing ||
    needsMariaDbStart ||
    data.services.some((s) => s.status === "error" || s.status === "starting");

  const renderPopover = (placement: "above" | "below") => {
    const positionClasses =
      placement === "above"
        ? "bottom-full mb-2 right-0 w-[calc(100vw-1.5rem)] sm:w-[440px]"
        : "left-4 right-4 sm:left-auto sm:right-6 top-full mt-1.5 sm:w-[440px]";

    return (
      <div
        className={`absolute ${positionClasses} z-40 rounded-lg border border-dark-600 bg-dark-900 shadow-2xl p-3.5 space-y-3`}
      >
        <div className="flex items-center justify-between gap-2 pb-2 border-b border-dark-700">
          <div>
            <h3 className="text-xs font-semibold text-dark-50">Local Runtime Services</h3>
            <p className="text-[11px] text-dark-400 mt-0.5">{data.summary}</p>
          </div>
          <Link
            to="/system"
            onClick={() => setPopoverOpen(false)}
            className="text-[11px] font-medium text-rust-400 hover:text-rust-300 shrink-0"
          >
            System Telemetry →
          </Link>
        </div>
        <div className="divide-y divide-dark-800">
          {data.services.map((svc) => {
            const st = statusIndicator(svc.status);
            const href = serviceRoute(svc.id);
            return (
              <div key={svc.id} className="py-2 flex items-center justify-between gap-3">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <span className={`w-2 h-2 rounded-full shrink-0 ${st.dot}`} />
                    <span className="text-xs font-semibold text-dark-100">{svc.name}</span>
                    {svc.port ? (
                      <span className="text-[10px] font-mono text-dark-400">:{svc.port}</span>
                    ) : null}
                  </div>
                  <p className="text-[11px] text-dark-400 truncate mt-0.5 pl-4">{svc.detail}</p>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  {svc.id === "mariadb" && (svc.status === "stopped" || svc.status === "error") && onStartMariaDb ? (
                    <button
                      type="button"
                      onClick={onStartMariaDb}
                      disabled={startingMariaDb}
                      className="px-2 py-1 rounded bg-rust-500 hover:bg-rust-600 text-white text-[11px] font-semibold disabled:opacity-50"
                    >
                      {startingMariaDb ? "Starting..." : "Start"}
                    </button>
                  ) : href ? (
                    <Link
                      to={href}
                      onClick={() => setPopoverOpen(false)}
                      className="px-2 py-1 rounded bg-dark-800 hover:bg-dark-700 border border-dark-700 text-[11px] text-dark-200"
                    >
                      Open
                    </Link>
                  ) : (
                    <span className="text-[11px] font-mono text-dark-400">{st.label}</span>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </div>
    );
  };

  // Compact floating pill when collapsed & healthy — anchored fixed bottom-right so it never leaves a strip above .page-header
  if (collapsed && !hasAttention) {
    return (
      <div
        ref={popoverRef}
        role="status"
        aria-live="polite"
        className="fixed bottom-3 right-3 z-30 pointer-events-auto"
      >
        <div className="inline-flex items-center rounded-full bg-dark-900/90 border border-emerald-500/30 text-emerald-300 shadow-lg backdrop-blur-sm">
          <button
            type="button"
            onClick={() => setPopoverOpen((v) => !v)}
            aria-expanded={popoverOpen}
            className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-l-full text-[11px] font-mono hover:bg-dark-800 transition-colors"
            title={data.summary}
          >
            <span className="w-1.5 h-1.5 rounded-full bg-emerald-400" />
            System Ready ({readyCount}/{totalCount})
          </button>
          <button
            type="button"
            onClick={() => {
              setPopoverOpen(false);
              onToggleCollapse();
            }}
            className="pr-2 pl-1 py-1 rounded-r-full text-dark-400 hover:text-dark-100 hover:bg-dark-800 transition-colors"
            title="Expand status bar"
            aria-label="Expand status bar"
          >
            <svg className="w-3 h-3" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
              <path strokeLinecap="round" strokeLinejoin="round" d="m4.5 15.75 7.5-7.5 7.5 7.5" />
            </svg>
          </button>
        </div>

        {popoverOpen && renderPopover("above")}
      </div>
    );
  }

  return (
    <div
      ref={popoverRef}
      role="status"
      aria-live="polite"
      className={`relative border-b px-4 lg:px-6 py-1.5 transition-colors ${
        data.initializing
          ? "bg-amber-500/10 border-amber-500/30"
          : needsMariaDbStart
          ? "bg-warn-500/10 border-warn-500/30"
          : "bg-dark-900/75 border-dark-700/70"
      }`}
    >
      {/* Single-line sleek telemetry strip */}
      <div className="flex items-center justify-between gap-2 min-h-[28px]">
        {/* Left: Status badge + inline compact service chips */}
        <div className="flex items-center gap-2 min-w-0 overflow-x-auto no-scrollbar">
          <button
            type="button"
            onClick={() => setPopoverOpen((v) => !v)}
            aria-expanded={popoverOpen}
            className="inline-flex items-center gap-1.5 shrink-0 text-xs font-medium hover:opacity-90 transition-opacity focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500 rounded px-1 -mx-1"
            title="Inspect local services"
          >
            {data.initializing ? (
              <span className="w-3.5 h-3.5 border-2 border-amber-400 border-t-transparent rounded-full animate-spin shrink-0" />
            ) : needsMariaDbStart ? (
              <span className="w-2 h-2 rounded-full bg-warn-400 shrink-0" />
            ) : (
              <span className="w-2 h-2 rounded-full bg-emerald-400 shrink-0" />
            )}
            <span
              className={`font-semibold whitespace-nowrap ${
                data.initializing
                  ? "text-amber-200"
                  : needsMariaDbStart
                  ? "text-warn-300"
                  : "text-emerald-300"
              }`}
            >
              {data.initializing
                ? "Starting Services"
                : needsMariaDbStart
                ? "Database Offline"
                : "System Ready"}
            </span>
            <span className="text-[11px] font-mono text-dark-400">
              {readyCount}/{totalCount}
            </span>
          </button>

          <span className="h-3.5 w-px bg-dark-700 shrink-0 hidden sm:inline-block" aria-hidden="true" />

          {/* Compact single-row service chips */}
          <div className="flex items-center gap-1.5 overflow-x-auto">
            {data.services.map((svc) => {
              const st = statusIndicator(svc.status);
              const portLabel = svc.port ? ` :${svc.port}` : "";
              const statusText =
                svc.status === "ready" && portLabel
                  ? `Ready${portLabel}`
                  : svc.status === "ready" && svc.active_workers !== undefined
                  ? `Ready (${svc.active_workers} active)`
                  : st.label;

              const chipInner = (
                <span
                  title={`${svc.name}: ${svc.detail}`}
                  className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded border text-[11px] font-mono whitespace-nowrap transition-colors ${st.chip}`}
                >
                  <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${st.dot}`} />
                  <span className="font-medium">{svc.name}</span>
                  <span className="opacity-75">{statusText}</span>
                </span>
              );

              const href = serviceRoute(svc.id);
              return href ? (
                <Link key={svc.id} to={href} className="shrink-0">
                  {chipInner}
                </Link>
              ) : (
                <span key={svc.id} className="shrink-0">
                  {chipInner}
                </span>
              );
            })}
          </div>
        </div>

        {/* Right: Quick actions, InfoTip, Details popover trigger, Collapse */}
        <div className="flex items-center gap-1.5 shrink-0">
          {needsMariaDbStart && onStartMariaDb && (
            <button
              type="button"
              onClick={onStartMariaDb}
              disabled={startingMariaDb}
              className="px-2.5 py-1 rounded bg-rust-500 hover:bg-rust-600 text-white text-[11px] font-semibold transition-colors disabled:opacity-50"
            >
              {startingMariaDb ? "Starting..." : "Start MariaDB"}
            </button>
          )}
          <MetricInfoTip
            label="Local Services Status"
            description="Live status of the bundled local runtime services powering your sites on this machine."
            items={[
              "HTTP Router handles .local / .test domains and HTTPS termination.",
              "PHP & Workers spawn on-demand per active site to keep RAM low.",
              "MariaDB provides local databases; Mail Catcher captures outbound SMTP on port 1025.",
            ]}
            ctaLabel="Manage Services & Updates"
            ctaTo="/settings?tab=services"
          />
          {onRefresh && (
            <button
              type="button"
              onClick={onRefresh}
              className="p-1 rounded text-dark-400 hover:text-dark-100 hover:bg-dark-800 transition-colors"
              title="Refresh service status"
              aria-label="Refresh service status"
            >
              <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  d="M16.023 9.348h4.992v-.001M2.985 19.644v-4.992m0 0h4.992m-4.993 0 3.181 3.183a8.25 8.25 0 0 0 13.803-3.7M4.031 9.865a8.25 8.25 0 0 1 13.803-3.7l3.181 3.182m0-4.991v4.99"
                />
              </svg>
            </button>
          )}
          <button
            type="button"
            onClick={() => setPopoverOpen((v) => !v)}
            className="px-2 py-0.5 rounded border border-dark-700 bg-dark-800/80 hover:bg-dark-700 text-[11px] font-mono text-dark-300 hover:text-dark-100 transition-colors hidden md:inline-flex items-center gap-1"
            aria-expanded={popoverOpen}
          >
            <span>Services</span>
            <svg
              className={`w-3 h-3 transition-transform ${popoverOpen ? "rotate-180" : ""}`}
              fill="none"
              viewBox="0 0 24 24"
              stroke="currentColor"
              strokeWidth={2}
            >
              <path strokeLinecap="round" strokeLinejoin="round" d="m19.5 8.25-7.5 7.5-7.5-7.5" />
            </svg>
          </button>
          {!hasAttention && (
            <button
              type="button"
              onClick={onToggleCollapse}
              className="p-1 rounded text-dark-400 hover:text-dark-100 hover:bg-dark-800 transition-colors text-[11px]"
              title="Minimize status bar"
              aria-label="Minimize status bar"
            >
              <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                <path strokeLinecap="round" strokeLinejoin="round" d="M6 18 18 6M6 6l12 12" />
              </svg>
            </button>
          )}
        </div>
      </div>

      {/* Expandable Service Inspector Popover */}
      {popoverOpen && renderPopover("below")}
    </div>
  );
}

export default function ServiceReadinessBanner() {
  const desktop = isDesktopApp();
  const [data, setData] = useState<ServicesStatusPayload | null>(null);
  const [startingMariaDb, setStartingMariaDb] = useState(false);
  const [collapsed, setCollapsed] = useState<boolean>(() => {
    try {
      return sessionStorage.getItem("dp:services-bar-collapsed") === "true";
    } catch {
      return false;
    }
  });

  const fetchStatus = useCallback(async () => {
    if (!desktop) return;
    try {
      const res = await api.get<ServicesStatusPayload>("/system/services-status");
      if (res && Array.isArray(res.services)) {
        setData(res);
      }
    } catch {
      // Ignore transient poll errors while backend initializes
    }
  }, [desktop]);

  useEffect(() => {
    if (!desktop) return;
    void fetchStatus();
  }, [desktop, fetchStatus]);

  useEffect(() => {
    if (!desktop || !data) return;
    const intervalMs = data.initializing ? 1200 : 15000;
    const id = setInterval(() => {
      void fetchStatus();
    }, intervalMs);
    return () => clearInterval(id);
  }, [desktop, data, fetchStatus]);

  useEffect(() => {
    if (!desktop) return;
    const onNotify = (e: Event) => {
      const cat = (e as CustomEvent<{ meta?: { category?: string } }>).detail?.meta?.category;
      if (cat === "system" || cat === "mariadb" || cat === "site" || cat === "php") {
        void fetchStatus();
      }
    };
    window.addEventListener("dp:global-notify", onNotify);
    return () => window.removeEventListener("dp:global-notify", onNotify);
  }, [desktop, fetchStatus]);

  const handleToggleCollapse = () => {
    setCollapsed((prev) => {
      const next = !prev;
      try {
        sessionStorage.setItem("dp:services-bar-collapsed", next ? "true" : "false");
      } catch {
        // Ignore storage errors
      }
      return next;
    });
  };

  const handleStartMariaDb = async () => {
    setStartingMariaDb(true);
    try {
      const res = await api.post<{ ok?: boolean; port?: number }>("/mariadb/start", {});
      showGlobalNotification(
        "success",
        `MariaDB started cleanly on 127.0.0.1:${res?.port || 3306}`,
        "MariaDB Started",
        `Port: ${res?.port || 3306}`,
        { category: "mariadb", target: "MariaDB", dedupeKey: "mariadb-start" }
      );
      await fetchStatus();
    } catch (err) {
      const info = buildAlertDetails(err, {
        context: "Start MariaDB service",
        category: "mariadb",
        target: "MariaDB",
        dedupeKey: "mariadb-start",
      });
      showGlobalNotification("error", info.message, "MariaDB Start Failed", info.details, info.meta);
    } finally {
      setStartingMariaDb(false);
    }
  };

  if (!desktop || !data) return null;

  return (
    <ServiceReadinessView
      data={data}
      collapsed={collapsed}
      startingMariaDb={startingMariaDb}
      onToggleCollapse={handleToggleCollapse}
      onStartMariaDb={handleStartMariaDb}
      onRefresh={() => void fetchStatus()}
    />
  );
}
