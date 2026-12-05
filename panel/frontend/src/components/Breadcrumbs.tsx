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
export function Breadcrumbs({ items, className = "mb-5" }: BreadcrumbsProps) {
  return (
    <nav aria-label="Breadcrumb" className={className}>
      <ol className="flex items-center flex-wrap gap-1.5 text-sm">
        {items.map((item, idx) => {
          const isLast = idx === items.length - 1;
          return (
            <li key={`${item.label}-${idx}`} className="flex items-center gap-1.5">
              {idx > 0 && (
                <span aria-hidden="true" className="text-dark-400 select-none">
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
                  className={`text-dark-50 font-medium ${item.mono ? "font-mono" : ""}`}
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

interface SiteSubNavProps {
  siteId: string;
  isWordPress?: boolean;
  activeSection?: "overview" | "wordpress" | "files" | "backups" | "crons" | "deploy";
  onSelectTab?: (tab: "overview" | "wordpress") => void;
}

/**
 * Persistent site-context tab bar for fast, predictable switching between
 * Overview, WordPress, Files, Backups, Crons, and Deploy.
 */
export function SiteSubNav({
  siteId,
  isWordPress = false,
  activeSection,
  onSelectTab,
}: SiteSubNavProps) {
  const location = useLocation();
  const current =
    activeSection ??
    (location.pathname.endsWith("/files")
      ? "files"
      : location.pathname.endsWith("/backups")
        ? "backups"
        : location.pathname.endsWith("/crons")
          ? "crons"
          : location.pathname.endsWith("/deploy")
            ? "deploy"
            : location.pathname.endsWith("/wordpress")
              ? "wordpress"
              : "overview");

  const tabClass = (active: boolean) =>
    `px-3 py-1.5 rounded-md text-xs font-medium transition-colors whitespace-nowrap focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500 ${
      active
        ? "bg-rust-500/15 text-rust-400 border border-rust-500/30"
        : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/60 border border-transparent"
    }`;

  return (
    <nav
      aria-label="Site modules"
      className="flex items-center gap-1.5 overflow-x-auto pb-1 mb-6 border-b border-dark-700/80"
    >
      {onSelectTab ? (
        <button
          type="button"
          onClick={() => onSelectTab("overview")}
          aria-current={current === "overview" ? "page" : undefined}
          className={tabClass(current === "overview")}
        >
          Overview
        </button>
      ) : (
        <Link
          to={`/sites/${siteId}`}
          aria-current={current === "overview" ? "page" : undefined}
          className={tabClass(current === "overview")}
        >
          Overview
        </Link>
      )}

      {isWordPress &&
        (onSelectTab ? (
          <button
            type="button"
            onClick={() => onSelectTab("wordpress")}
            aria-current={current === "wordpress" ? "page" : undefined}
            className={tabClass(current === "wordpress")}
          >
            WordPress
          </button>
        ) : (
          <Link
            to={`/sites/${siteId}?tab=wordpress`}
            aria-current={current === "wordpress" ? "page" : undefined}
            className={tabClass(current === "wordpress")}
          >
            WordPress
          </Link>
        ))}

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
      {!isDesktopApp() && (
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
        Deploy
      </Link>
    </nav>
  );
}
