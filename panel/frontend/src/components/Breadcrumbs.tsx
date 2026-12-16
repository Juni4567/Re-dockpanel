import { Link, useLocation } from "react-router-dom";
import { isDesktopApp } from "../utils/desktop";

export interface BreadcrumbItem {
  label: string;
  to?: string;
  mono?: boolean;
}

interface BreadcrumbsProps {
  items: BreadcrumbItem[];
  className?: string;
}

/**
 * Accessible breadcrumb navigation bar (`<nav aria-label="Breadcrumb">`).
 */
export function Breadcrumbs({ items, className = "mb-4" }: BreadcrumbsProps) {
  return (
    <nav aria-label="Breadcrumb" className={className}>
      <ol className="flex items-center flex-wrap gap-1.5 text-xs">
        {items.map((item, idx) => {
          const isLast = idx === items.length - 1;
          return (
            <li key={`${item.label}-${idx}`} className="flex items-center gap-1.5">
              {idx > 0 && (
                <span aria-hidden="true" className="text-dark-500 select-none">
                  /
                </span>
              )}
              {item.to && !isLast ? (
                <Link
                  to={item.to}
                  className={`text-dark-300 hover:text-dark-50 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500 rounded px-1 -mx-1 ${
                    item.mono ? "font-mono" : ""
                  }`}
                >
                  {item.label}
                </Link>
              ) : (
                <span
                  aria-current={isLast ? "page" : undefined}
                  className={`text-dark-100 font-medium ${item.mono ? "font-mono" : ""}`}
                >
                  {item.label}
                </span>
              )}
            </li>
          );
        })}
      </ol>
    </nav>
  );
}

export type SiteSectionKey =
  | "overview"
  | "wordpress"
  | "files"
  | "backups"
  | "config"
  | "security"
  | "logs"
  | "crons"
  | "deploy";

interface SiteSubNavProps {
  siteId: string;
  isWordPress?: boolean;
  activeSection?: SiteSectionKey;
  onSelectTab?: (tab: "overview" | "wordpress" | "config" | "security" | "logs") => void;
}

/**
 * Persistent site-context tab bar for predictable, zero-shift switching across
 * Overview, WordPress, Files, Backups, Config, Security, Logs, Crons, and Deploy.
 */
export function SiteSubNav({
  siteId,
  isWordPress = false,
  activeSection,
  onSelectTab,
}: SiteSubNavProps) {
  const location = useLocation();
  const desktop = isDesktopApp();
  const queryTab = new URLSearchParams(location.search).get("tab");

  const current: SiteSectionKey =
    activeSection ??
    (location.pathname.endsWith("/files")
      ? "files"
      : location.pathname.endsWith("/backups")
        ? "backups"
        : location.pathname.endsWith("/crons")
          ? "crons"
          : location.pathname.endsWith("/deploy")
            ? "deploy"
            : location.pathname.endsWith("/wordpress") || queryTab === "wordpress"
              ? "wordpress"
              : queryTab === "config"
                ? "config"
                : queryTab === "security"
                  ? "security"
                  : queryTab === "logs"
                    ? "logs"
                    : "overview");

  const tabClass = (active: boolean) =>
    `px-3 py-1.5 rounded-md text-xs font-medium transition-colors whitespace-nowrap focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500 ${
      active
        ? "bg-rust-500/15 text-rust-300 border border-rust-500/35 shadow-sm"
        : "text-dark-300 hover:text-dark-50 hover:bg-dark-800/80 border border-transparent"
    }`;

  const renderDetailTab = (
    key: "overview" | "wordpress" | "config" | "security" | "logs",
    label: string
  ) => {
    const isActive = current === key;
    if (onSelectTab) {
      return (
        <button
          key={key}
          type="button"
          onClick={() => onSelectTab(key)}
          aria-current={isActive ? "page" : undefined}
          className={tabClass(isActive)}
        >
          {label}
        </button>
      );
    }
    return (
      <Link
        key={key}
        to={key === "overview" ? `/sites/${siteId}` : `/sites/${siteId}?tab=${key}`}
        aria-current={isActive ? "page" : undefined}
        className={tabClass(isActive)}
      >
        {label}
      </Link>
    );
  };

  return (
    <nav
      aria-label="Site modules"
      className="flex items-center gap-1 overflow-x-auto pb-2 border-b border-dark-700/80"
    >
      {renderDetailTab("overview", "Overview")}
      {isWordPress && renderDetailTab("wordpress", "WordPress")}
      <Link
        to={`/sites/${siteId}/files`}
        aria-current={current === "files" ? "page" : undefined}
        className={tabClass(current === "files")}
      >
        Files
      </Link>
      <Link
        to={`/sites/${siteId}/backups`}
        aria-current={current === "backups" ? "page" : undefined}
        className={tabClass(current === "backups")}
      >
        Backups
      </Link>
      {renderDetailTab("config", "Config")}
      {!desktop && renderDetailTab("security", "Security")}
      {renderDetailTab("logs", "Logs")}
      {!desktop && (
        <Link
          to={`/sites/${siteId}/crons`}
          aria-current={current === "crons" ? "page" : undefined}
          className={tabClass(current === "crons")}
        >
          Crons
        </Link>
      )}
      <Link
        to={`/sites/${siteId}/deploy`}
        aria-current={current === "deploy" ? "page" : undefined}
        className={tabClass(current === "deploy")}
      >
        {desktop ? "Git" : "Deploy"}
      </Link>
    </nav>
  );
}
