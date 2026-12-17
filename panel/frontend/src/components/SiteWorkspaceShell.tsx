import type { ReactNode } from "react";
import { Breadcrumbs, SiteSubNav, type SiteSectionKey } from "./Breadcrumbs";
import SiteThumbnail from "./SiteThumbnail";
import DesktopSiteActions from "./DesktopSiteActions";
import { isDesktopApp } from "../utils/desktop";
import { buildSiteExternalUrl } from "./PortConflictModal";
import { useDesktopPorts } from "../hooks/useDesktopPorts";

export interface SiteShellInfo {
  id: string;
  domain: string;
  runtime?: string;
  status?: string;
  enabled?: boolean;
  ssl_enabled?: boolean;
  php_version?: string | null;
  php_preset?: string | null;
  is_wordpress?: boolean;
}

const RUNTIME_LABELS: Record<string, string> = {
  static: "Static HTML",
  php: "PHP",
  proxy: "Reverse Proxy",
  node: "Node.js",
  python: "Python",
};

const STATUS_BADGE: Record<string, string> = {
  active: "bg-emerald-500/15 text-emerald-300 border-emerald-500/30",
  stopped: "bg-dark-700 text-dark-300 border-dark-600",
  creating: "bg-amber-500/15 text-amber-300 border-amber-500/30",
  error: "bg-danger-500/15 text-danger-300 border-danger-500/30",
};

const SECTION_LABELS: Record<SiteSectionKey, string | null> = {
  overview: null,
  wordpress: "WordPress",
  files: "Files",
  backups: "Backups",
  config: "Config",
  security: "Security",
  logs: "Logs",
  crons: "Cron Jobs",
  deploy: "Git & Deploy",
};

export interface SiteWorkspaceShellProps {
  siteId: string;
  site: SiteShellInfo | null;
  activeSection: SiteSectionKey;
  isWordPress?: boolean;
  activePort?: number | null;
  sslPort?: number | null;
  /** Optional score pills (e.g. Health / Settings) rendered cleanly in the header strip. */
  badges?: ReactNode;
  /** Optional custom actions on the right of the pinned header (e.g. Disable, Rename, Delete on Overview). */
  headerActions?: ReactNode;
  onSelectTab?: (tab: "overview" | "wordpress" | "config" | "security" | "logs") => void;
  onSiteStatusChange?: (status: string) => void;
  onSiteError?: (msg: string) => void;
  className?: string;
  children?: ReactNode;
}

/**
 * Persistent site workspace frame shared across Overview, WordPress, Files,
 * Backups, Config, Security, Logs, Crons, and Git/Deploy so switching tabs
 * keeps the exact same site identity header and tab bar with zero layout jump.
 */
export default function SiteWorkspaceShell({
  siteId,
  site,
  activeSection,
  isWordPress,
  activePort,
  sslPort,
  badges,
  headerActions,
  onSelectTab,
  onSiteStatusChange,
  onSiteError,
  className = "",
  children,
}: SiteWorkspaceShellProps) {
  const desktop = isDesktopApp();
  const desktopPorts = useDesktopPorts(activePort === undefined && sslPort === undefined);
  const effectiveActivePort = activePort ?? desktopPorts.activePort;
  const effectiveSslPort = sslPort !== undefined ? sslPort : desktopPorts.sslPort;
  const domain = site?.domain || "Loading site...";
  const sectionLabel = SECTION_LABELS[activeSection];
  const wpFlag = Boolean(isWordPress || site?.php_preset === "wordpress" || site?.is_wordpress);

  const externalUrl = site?.domain
    ? desktop
      ? effectiveSslPort && site.ssl_enabled
        ? buildSiteExternalUrl(site.domain, effectiveSslPort, true)
        : buildSiteExternalUrl(site.domain, effectiveActivePort || 80, false)
      : `${site.ssl_enabled ? "https" : "http"}://${site.domain}`
    : null;

  const statusText = site?.enabled === false ? "disabled" : site?.status || "active";
  const statusClasses =
    site?.enabled === false
      ? "bg-warn-500/15 text-warn-300 border-warn-500/30"
      : STATUS_BADGE[statusText] || "bg-dark-700 text-dark-200 border-dark-600";

  return (
    <div className={`px-5 py-5 lg:px-7 lg:py-6 ${className}`}>
      <Breadcrumbs
        className="mb-3"
        items={[
          { label: "Sites", to: "/sites" },
          {
            label: domain,
            to: sectionLabel ? `/sites/${siteId}` : undefined,
            mono: true,
          },
          ...(sectionLabel ? [{ label: sectionLabel }] : []),
        ]}
      />

      {/* Persistent Compact Site Identity Bar */}
      <div className="bg-dark-800/70 border border-dark-700/80 rounded-xl px-4 py-3 mb-4 flex flex-col lg:flex-row lg:items-center justify-between gap-3">
        <div className="flex items-center gap-3.5 min-w-0">
          {/* Compact Site Thumbnail */}
          <div className="w-14 h-10 rounded-lg border border-dark-600 bg-dark-900 shrink-0 overflow-hidden relative group/thumb">
            {site?.domain ? (
              <>
                <SiteThumbnail domain={site.domain} showRefresh className="w-full h-full" w={320} />
                {externalUrl && (
                  <a
                    href={externalUrl}
                    target="_blank"
                    rel="noreferrer"
                    className="absolute inset-0 bg-black/65 opacity-0 group-hover/thumb:opacity-100 group-focus-within/thumb:opacity-100 focus-visible:opacity-100 flex items-center justify-center transition-opacity text-white text-[10px] font-semibold"
                    title="Open site in new tab"
                  >
                    Visit
                  </a>
                )}
              </>
            ) : (
              <div className="w-full h-full bg-dark-700 animate-pulse" />
            )}
          </div>

          <div className="min-w-0">
            <div className="flex items-center gap-2 flex-wrap">
              <h1 className="text-sm sm:text-base font-semibold text-dark-50 font-mono tracking-tight truncate">
                {domain}
              </h1>
              {externalUrl && (
                <a
                  href={externalUrl}
                  target="_blank"
                  rel="noreferrer"
                  className="text-dark-400 hover:text-rust-400 transition-colors shrink-0"
                  title={`Open ${externalUrl}`}
                  aria-label={`Open ${domain} in new tab`}
                >
                  <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                    <path
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      d="M13.5 6H5.25A2.25 2.25 0 003 8.25v10.5A2.25 2.25 0 005.25 21h10.5A2.25 2.25 0 0018 18.75V10.5m-10.5 6L21 3m0 0h-5.25M21 3v5.25"
                    />
                  </svg>
                </a>
              )}
              <span className={`inline-flex items-center px-2 py-0.5 rounded-full text-[11px] font-medium border ${statusClasses}`}>
                {statusText}
              </span>
              {site?.runtime && (
                <span className="inline-flex items-center px-2 py-0.5 rounded bg-dark-900/80 border border-dark-700 text-[11px] font-mono text-dark-200">
                  {RUNTIME_LABELS[site.runtime] || site.runtime}
                  {site.runtime === "php" && site.php_version ? ` ${site.php_version}` : ""}
                </span>
              )}
              {site?.php_preset && site.php_preset !== "generic" && (
                <span className="inline-flex items-center px-2 py-0.5 rounded bg-accent-500/10 border border-accent-500/25 text-[11px] font-medium text-accent-300 capitalize">
                  {site.php_preset}
                </span>
              )}
              {site?.ssl_enabled && (
                <span
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-emerald-500/10 border border-emerald-500/25 text-[11px] font-mono text-emerald-300"
                  title="HTTPS enabled"
                >
                  HTTPS
                </span>
              )}
              {badges}
            </div>
          </div>
        </div>

        {/* Right: Consistent Quick Actions */}
        <div className="flex items-center gap-2 flex-wrap lg:justify-end">
          {desktop && site && !headerActions && (
            <DesktopSiteActions
              domain={site.domain}
              siteId={site.id}
              status={site.status || "active"}
              onStatusChange={onSiteStatusChange}
              onError={onSiteError}
            />
          )}
          {headerActions}
        </div>
      </div>

      {/* Persistent Tab Bar — Identical position across every site view */}
      <div className="mb-5">
        <SiteSubNav
          siteId={siteId}
          isWordPress={wpFlag}
          activeSection={activeSection}
          onSelectTab={onSelectTab}
        />
      </div>

      {children}
    </div>
  );
}
