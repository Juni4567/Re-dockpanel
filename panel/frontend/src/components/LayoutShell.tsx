import { useState, useEffect, lazy, Suspense } from "react";
import { Link, Navigate, Outlet, useLocation } from "react-router-dom";
import { LayoutStateProvider, useLayoutState, isLightTheme } from "../context/LayoutStateContext";
import { useServer } from "../context/ServerContext";
import { useBranding } from "../context/BrandingContext";
import { GlobalNotificationBanner } from "../context/NotificationContext";
import { navGroups } from "../data/navItems";
import CommandPalette from "./CommandPalette";
import ServiceReadinessBanner from "./ServiceReadinessBanner";
import PageErrorBoundary from "./PageErrorBoundary";
import { CommandHeaderChrome, CommandSidebarChrome } from "./CommandLayout";

const GlassSidebarChrome = lazy(() =>
  import("./GlassLayout").then((m) => ({ default: m.GlassSidebarChrome }))
);
const GlassMobileHeaderChrome = lazy(() =>
  import("./GlassLayout").then((m) => ({ default: m.GlassMobileHeaderChrome }))
);
const AtlasTopbarChrome = lazy(() =>
  import("./AtlasLayout").then((m) => ({ default: m.AtlasTopbarChrome }))
);
const AtlasMobileDrawer = lazy(() =>
  import("./AtlasLayout").then((m) => ({ default: m.AtlasMobileDrawer }))
);

function resolveRouteTitle(pathname: string): string {
  for (const group of navGroups) {
    for (const item of group.items) {
      if (item.to === pathname) return item.label;
    }
  }
  if (/^\/sites\/[^/]+\/files$/.test(pathname)) return "Files";
  if (/^\/sites\/[^/]+\/backups$/.test(pathname)) return "Backups";
  if (/^\/sites\/[^/]+\/crons$/.test(pathname)) return "Cron Jobs";
  if (/^\/sites\/[^/]+\/deploy$/.test(pathname)) return "Git & Deploy";
  if (/^\/sites\/[^/]+$/.test(pathname)) return "Site Details";
  return "";
}

function LayoutShellInner({ layout }: { layout: string }) {
  const state = useLayoutState();
  const { activeServerId } = useServer();
  const branding = useBranding();
  const location = useLocation();
  const isLight = isLightTheme(state.theme);

  useEffect(() => {
    if (typeof document === "undefined") return;
    const panelTitle = branding.hideBranding
      ? "Control Panel"
      : branding.panelName && branding.panelName !== "DockPanel"
        ? branding.panelName
        : "Re-DockPanel";
    const pageTitle = resolveRouteTitle(location.pathname);
    document.title = pageTitle ? `${pageTitle} — ${panelTitle}` : panelTitle;
  }, [location.pathname, branding.panelName, branding.hideBranding]);

  const [showHeader, setShowHeader] = useState(
    () => localStorage.getItem("dp-show-header") === "true"
  );
  const [flatNav, setFlatNav] = useState(
    () => localStorage.getItem("dp-flat-nav") === "true"
  );

  useEffect(() => {
    const handler = () => {
      setShowHeader(localStorage.getItem("dp-show-header") === "true");
      setFlatNav(localStorage.getItem("dp-flat-nav") === "true");
    };
    window.addEventListener("dp-layout-options-change", handler);
    return () => window.removeEventListener("dp-layout-options-change", handler);
  }, []);

  if (state.loading) {
    return (
      <div className="flex items-center justify-center h-screen bg-dark-900">
        <div className="w-8 h-8 border-4 border-rust-500 border-t-transparent rounded-full animate-spin" />
      </div>
    );
  }

  if (!state.user.email) {
    return <Navigate to="/login" replace />;
  }

  const isCommand = layout !== "glass" && layout !== "atlas";
  const isGlass = layout === "glass";
  const isAtlas = layout === "atlas";

  // Keep a SINGLE outer flex container and a SINGLE persistent <main>/<Outlet>
  // at a fixed React tree slot so switching layouts (Command <-> Glass <-> Atlas)
  // never unmounts the mounted page, preserving terminal sessions, editors, and forms.
  return (
    <div className={`flex h-screen bg-dark-900 ${isAtlas ? "flex-col" : ""}`}>
      <CommandPalette />

      {/* Skip to content */}
      <a
        href="#main-content"
        className="sr-only focus:not-sr-only focus:absolute focus:z-[100] focus:top-2 focus:left-2 focus:px-4 focus:py-2 focus:bg-accent-600 focus:text-white focus:rounded-lg"
      >
        Skip to main content
      </a>

      {/* Slot 1: Layout-specific primary navigation chrome */}
      {isCommand && (
        <CommandSidebarChrome showHeader={showHeader} flatNav={flatNav} />
      )}
      {isGlass && (
        <Suspense fallback={null}>
          <GlassSidebarChrome flatNav={flatNav} />
        </Suspense>
      )}
      {isAtlas && (
        <Suspense fallback={null}>
          <AtlasTopbarChrome />
        </Suspense>
      )}

      {/* Slot 2: Persistent content column (same element + position across all layouts) */}
      <div
        className={`flex-1 min-w-0 flex flex-col overflow-hidden ${
          isCommand && showHeader ? "h-screen" : ""
        }`}
      >
        {isCommand && <CommandHeaderChrome showHeader={showHeader} />}
        {isGlass && (
          <Suspense fallback={null}>
            <GlassMobileHeaderChrome />
          </Suspense>
        )}

        {/* Shared 2FA enforcement warning */}
        {state.twoFaEnforced && !state.twoFaEnabled && (
          <div
            className={`border-b px-4 py-3 flex items-center justify-between shrink-0 ${
              isLight
                ? "bg-warn-500/5 border-warn-500/20"
                : "bg-warn-500/10 border-warn-500/20"
            }`}
          >
            <div className="flex items-center gap-2">
              <svg
                className="w-5 h-5 text-warn-400 shrink-0"
                fill="none"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth={1.5}
                aria-hidden="true"
              >
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  d="M12 9v3.75m-9.303 3.376c-.866 1.5.217 3.374 1.948 3.374h14.71c1.73 0 2.813-1.874 1.948-3.374L13.949 3.378c-.866-1.5-3.032-1.5-3.898 0L2.697 16.126ZM12 15.75h.007v.008H12v-.008Z"
                />
              </svg>
              <span className="text-sm text-warn-400 font-medium">
                Two-factor authentication is required. Enable it from My Account.
              </span>
            </div>
            <Link
              to="/account"
              className="px-3 py-1.5 bg-warn-500 text-dark-900 rounded text-xs font-bold hover:bg-warn-400 transition-colors shrink-0"
            >
              Set Up 2FA
            </Link>
          </div>
        )}

        <main
          id="main-content"
          className={`flex-1 ${
            isCommand && showHeader ? "overflow-y-auto bg-dark-950" : "overflow-auto"
          }`}
        >
          <ServiceReadinessBanner />
          <GlobalNotificationBanner />
          <PageErrorBoundary resetKey={`${location.pathname}:${activeServerId ?? "local"}`}>
            <Outlet key={activeServerId ?? "local"} />
          </PageErrorBoundary>
        </main>
      </div>

      {/* Slot 3: Atlas mobile drawer */}
      {isAtlas && (
        <Suspense fallback={null}>
          <AtlasMobileDrawer />
        </Suspense>
      )}
    </div>
  );
}

export default function LayoutShell() {
  const [layout, setLayout] = useState(() => {
    const stored = localStorage.getItem("dp-layout") || "command";
    // Migrate Nexus layout -> Command with header + flat nav
    if (stored === "nexus") {
      localStorage.setItem("dp-layout", "command");
      localStorage.setItem("dp-show-header", "true");
      localStorage.setItem("dp-flat-nav", "true");
      return "command";
    }
    return stored;
  });

  useEffect(() => {
    const handler = () => setLayout(localStorage.getItem("dp-layout") || "command");
    window.addEventListener("dp-layout-change", handler);
    return () => window.removeEventListener("dp-layout-change", handler);
  }, []);

  return (
    <LayoutStateProvider layout={layout}>
      <LayoutShellInner layout={layout} />
    </LayoutStateProvider>
  );
}
