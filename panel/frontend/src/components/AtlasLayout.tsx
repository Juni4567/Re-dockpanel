import { useCallback, useEffect, useRef, useState } from "react";
import { NavLink, Link, useLocation, useNavigate } from "react-router-dom";
import { useLayoutState, badgeCount, isLightTheme } from "../hooks/useLayoutState";
import { useServer } from "../context/ServerContext";
import { useBranding } from "../context/BrandingContext";
import { Icon } from "../data/icons";
import LayoutSwitcher from "./LayoutSwitcher";
import { useDialogA11y } from "./Modal";
import { PANEL_VERSION } from "../constants";
import { isDesktopApp, getCommandShortcutLabel } from "../utils/desktop";

function BrandMark() {
  const branding = useBranding();

  if (branding.logoUrl) {
    return (
      <img
        src={branding.logoUrl}
        alt={branding.panelName}
        className="h-8 w-auto max-w-[140px] object-contain"
      />
    );
  }

  return (
    <>
      <div className="w-8 h-8 bg-rust-500 rounded-md flex items-center justify-center shrink-0">
        <svg
          className="w-5 h-5 text-dark-950"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2.5"
          aria-hidden="true"
        >
          <path d="M5 16h4" strokeLinecap="square" />
          <path d="M5 12h8" strokeLinecap="square" />
          <path d="M5 8h6" strokeLinecap="square" />
          <rect x="16" y="7" width="4" height="4" fill="currentColor" stroke="none" />
          <rect x="16" y="13" width="4" height="4" fill="currentColor" stroke="none" />
        </svg>
      </div>
      {!branding.hideBranding && (
        <span className="text-sm font-bold whitespace-nowrap">
          {branding.panelName === "DockPanel" ? (
            <>
              <span className="text-rust-400">Re-Dock</span>
              <span className="text-dark-50">Panel</span>
            </>
          ) : (
            <span className="text-dark-50">{branding.panelName}</span>
          )}
        </span>
      )}
    </>
  );
}

export function AtlasTopbarChrome() {
  const {
    user,
    logout,
    theme,
    cycleTheme,
    firingCount,
    incidentCount,
    notifCount,
    apiHealthy,
    canSeeHealth,
    sidebarOpen,
    setSidebarOpen,
    visibleGroups,
  } = useLayoutState();
  const isLight = isLightTheme(theme);
  const isDesktop = isDesktopApp();
  const { servers, activeServer, setActiveServerId } = useServer();
  const location = useLocation();
  const navigate = useNavigate();
  const [openGroup, setOpenGroup] = useState<string | null>(null);
  const navRef = useRef<HTMLElement>(null);

  useEffect(() => {
    setOpenGroup(null);
  }, [location.pathname, location.search]);

  useEffect(() => {
    if (!openGroup) return;
    const onPointerDown = (e: MouseEvent) => {
      if (navRef.current && !navRef.current.contains(e.target as Node)) {
        setOpenGroup(null);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpenGroup(null);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [openGroup]);

  const isItemActive = (to: string) =>
    to === "/"
      ? location.pathname === "/"
      : location.pathname === to || location.pathname.startsWith(`${to}/`);

  return (
    <header className="sticky top-0 z-40 bg-dark-950 border-b border-dark-600 h-14 shrink-0">
      <div className="flex items-center h-full px-4">
        {/* Mobile hamburger */}
        <button
          type="button"
          className="md:hidden p-2 text-dark-200 hover:text-dark-50 mr-2"
          onClick={() => setSidebarOpen(true)}
          aria-label="Open navigation"
          aria-expanded={sidebarOpen}
        >
          <Icon name="hamburger" className="w-5 h-5" />
        </button>

        {/* Logo */}
        <Link to="/" className="flex items-center gap-2 shrink-0 mr-6">
          <BrandMark />
          <span className="hidden sm:inline-flex items-center gap-1 text-[10px] font-mono text-rust-400 bg-rust-500/10 border border-rust-500/20 px-1.5 py-0.5 rounded">
            v{PANEL_VERSION}
          </span>
        </Link>

        {/* Desktop nav groups */}
        <nav
          ref={navRef}
          aria-label="Main navigation"
          className="hidden md:flex items-center gap-1 flex-1 min-w-0 py-1"
        >
          {visibleGroups.map((group) => {
            if (group.items.length === 1) {
              const item = group.items[0];
              return (
                <NavLink
                  key={item.to}
                  to={item.to}
                  end={item.to === "/"}
                  onClick={() => setOpenGroup(null)}
                  className={({ isActive }) =>
                    `flex items-center gap-1.5 px-3 py-1.5 text-sm rounded-md whitespace-nowrap shrink-0 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500 ${
                      isActive
                        ? "bg-rust-500/10 text-rust-400 font-medium"
                        : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/30"
                    }`
                  }
                >
                  <Icon name={item.iconName} className="w-4 h-4 shrink-0" />
                  <span>{item.label}</span>
                </NavLink>
              );
            }

            const isOpen = openGroup === group.key;
            const groupActive = group.items.some((item) => isItemActive(item.to));
            const hasMonitoring = group.items.some((item) => item.to === "/monitoring");

            return (
              <div key={group.key} className="relative">
                <button
                  type="button"
                  aria-expanded={isOpen}
                  aria-haspopup="menu"
                  onClick={() => setOpenGroup(isOpen ? null : group.key)}
                  className={`flex items-center gap-1.5 px-3 py-1.5 text-sm rounded-md whitespace-nowrap shrink-0 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rust-500 ${
                    groupActive || isOpen
                      ? "bg-rust-500/10 text-rust-400 font-medium"
                      : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/30"
                  }`}
                >
                  <span>{group.label}</span>
                  {hasMonitoring && firingCount > 0 && (
                    <span
                      title={`${firingCount} firing alert${firingCount === 1 ? "" : "s"}`}
                      className="px-1.5 py-0.5 text-[10px] font-bold bg-danger-500 text-white rounded-full"
                    >
                      {badgeCount(firingCount)}
                    </span>
                  )}
                  {hasMonitoring && incidentCount > 0 && (
                    <span
                      title={`${incidentCount} open incident${incidentCount === 1 ? "" : "s"}`}
                      className="px-1.5 py-0.5 text-[10px] font-bold bg-warn-500 text-dark-900 rounded-full"
                    >
                      {badgeCount(incidentCount)}
                    </span>
                  )}
                  <svg
                    className={`w-3.5 h-3.5 transition-transform ${isOpen ? "rotate-180" : ""}`}
                    fill="none"
                    viewBox="0 0 24 24"
                    stroke="currentColor"
                    strokeWidth={2}
                    aria-hidden="true"
                  >
                    <path strokeLinecap="round" strokeLinejoin="round" d="M19.5 8.25l-7.5 7.5-7.5-7.5" />
                  </svg>
                </button>

                {isOpen && (
                  <div
                    role="menu"
                    aria-label={group.label}
                    className="absolute left-0 top-full mt-1.5 min-w-[210px] bg-dark-900 border border-dark-600 rounded-lg shadow-xl py-1.5 z-50"
                  >
                    {group.items.map((item) => (
                      <NavLink
                        key={item.to}
                        to={item.to}
                        end={item.to === "/"}
                        role="menuitem"
                        onClick={() => setOpenGroup(null)}
                        className={({ isActive }) =>
                          `flex items-center gap-2.5 px-3.5 py-2 text-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-rust-500 ${
                            isActive
                              ? "bg-rust-500/10 text-rust-400 font-medium"
                              : "text-dark-200 hover:text-dark-50 hover:bg-dark-800"
                          }`
                        }
                      >
                        <Icon name={item.iconName} className="w-4 h-4 shrink-0" />
                        <span className="truncate">{item.label}</span>
                        {item.to === "/monitoring" && (firingCount > 0 || incidentCount > 0) && (
                          <span className="ml-auto flex items-center gap-1">
                            {firingCount > 0 && (
                              <span
                                title={`${firingCount} firing alert${firingCount === 1 ? "" : "s"}`}
                                className="px-1.5 py-0.5 text-[10px] font-bold bg-danger-500 text-white rounded-full"
                              >
                                {badgeCount(firingCount)}
                              </span>
                            )}
                            {incidentCount > 0 && (
                              <span
                                title={`${incidentCount} open incident${incidentCount === 1 ? "" : "s"}`}
                                className="px-1.5 py-0.5 text-[10px] font-bold bg-warn-500 text-dark-900 rounded-full"
                              >
                                {badgeCount(incidentCount)}
                              </span>
                            )}
                          </span>
                        )}
                      </NavLink>
                    ))}
                  </div>
                )}
              </div>
            );
          })}
        </nav>

        {/* Right actions */}
        <div className="flex items-center gap-1.5 sm:gap-2 shrink-0 ml-auto md:ml-4">
          {!isDesktop && servers.length > 1 && (
            <select
              aria-label="Select server"
              value={activeServer?.id || ""}
              onChange={(e) => {
                setActiveServerId(e.target.value);
                navigate("/");
              }}
              className="hidden md:block px-2 py-1 rounded-md bg-dark-800 border border-dark-600 text-xs text-dark-200 outline-none"
            >
              {servers.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          )}

          {/* Search */}
          <button
            type="button"
            onClick={() =>
              window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true }))
            }
            className="p-1.5 text-dark-300 hover:text-dark-100 rounded-md hover:bg-dark-700/30"
            title={`Search (${getCommandShortcutLabel()})`}
            aria-label="Search"
          >
            <Icon name="search" className="w-4 h-4" />
          </button>

          {/* Alert badge */}
          {!isDesktop && firingCount > 0 && (
            <Link
              to="/monitoring?tab=alerts"
              title={`${firingCount} firing alert${firingCount === 1 ? "" : "s"}`}
              className="px-2 py-1 text-xs font-bold bg-danger-500/15 text-danger-400 rounded-md"
            >
              {badgeCount(firingCount)} alert{firingCount > 1 ? "s" : ""}
            </Link>
          )}

          {/* Health dot (admins only) */}
          {canSeeHealth && (
            <div
              className={`w-2 h-2 rounded-full ${
                apiHealthy === null
                  ? "bg-dark-400"
                  : apiHealthy
                  ? "bg-rust-500"
                  : "bg-danger-500 animate-pulse"
              }`}
              title={
                apiHealthy === null
                  ? "Checking..."
                  : apiHealthy
                  ? "Healthy"
                  : "Health Issue"
              }
            />
          )}

          {/* Notification bell */}
          <Link
            to="/notifications"
            className="relative p-1.5 text-dark-300 hover:text-dark-100 rounded-md hover:bg-dark-700/30"
            title={
              notifCount > 0
                ? `${notifCount} unread notification${notifCount === 1 ? "" : "s"}`
                : "Notifications"
            }
            aria-label="Notifications"
          >
            <svg
              className="w-4 h-4"
              fill="none"
              viewBox="0 0 24 24"
              stroke="currentColor"
              strokeWidth={1.5}
            >
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                d="M14.857 17.082a23.848 23.848 0 005.454-1.31A8.967 8.967 0 0118 9.75v-.7V9A6 6 0 006 9v.75a8.967 8.967 0 01-2.312 6.022c1.733.64 3.56 1.085 5.455 1.31m5.714 0a24.255 24.255 0 01-5.714 0m5.714 0a3 3 0 11-5.714 0"
              />
            </svg>
            {notifCount > 0 && (
              <span className="absolute -top-0.5 -right-0.5 w-4 h-4 bg-danger-500 text-white text-[10px] font-bold rounded-full flex items-center justify-center">
                {badgeCount(notifCount)}
              </span>
            )}
          </Link>

          <span className="sm:hidden">
            <LayoutSwitcher variant={isLight ? "light" : "dark"} compact />
          </span>
          <span className="hidden sm:inline-flex">
            <LayoutSwitcher variant={isLight ? "light" : "dark"} />
          </span>

          <button
            type="button"
            onClick={cycleTheme}
            className="p-1.5 text-dark-300 hover:text-dark-100 rounded-md hover:bg-dark-700/30"
            title={`Theme: ${theme}`}
            aria-label="Cycle theme"
          >
            <svg
              className="w-4 h-4"
              fill="none"
              viewBox="0 0 24 24"
              stroke="currentColor"
              strokeWidth={1.5}
              aria-hidden="true"
            >
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                d="M4.098 19.902a3.75 3.75 0 0 0 5.304 0l6.401-6.402M6.75 21A3.75 3.75 0 0 1 3 17.25V4.125C3 3.504 3.504 3 4.125 3h5.25c.621 0 1.125.504 1.125 1.125v4.072M6.75 21a3.75 3.75 0 0 0 3.75-3.75V8.197M6.75 21h13.125c.621 0 1.125-.504 1.125-1.125v-5.25c0-.621-.504-1.125-1.125-1.125h-4.072M10.5 8.197l2.88-2.88c.438-.439 1.15-.439 1.59 0l3.712 3.713c.44.44.44 1.152 0 1.59l-2.88 2.88M6.75 17.25h.008v.008H6.75v-.008Z"
              />
            </svg>
          </button>

          <div className="flex items-center gap-2 pl-2 border-l border-dark-600">
            <span className="text-xs text-dark-300 hidden lg:block truncate max-w-[160px]">
              {user.email}
            </span>
            <button
              type="button"
              onClick={logout}
              className="p-1.5 text-dark-300 hover:text-dark-100 rounded-md hover:bg-dark-700/30"
              title="Logout"
              aria-label="Logout"
            >
              <Icon name="logout" className="w-4 h-4" />
            </button>
          </div>
        </div>
      </div>
    </header>
  );
}

export function AtlasMobileDrawer() {
  const {
    user,
    logout,
    firingCount,
    incidentCount,
    canSeeHealth,
    sidebarOpen,
    setSidebarOpen,
    visibleGroups,
  } = useLayoutState();
  const branding = useBranding();
  const isDesktop = isDesktopApp();
  const { servers, activeServer, setActiveServerId } = useServer();
  const location = useLocation();
  const navigate = useNavigate();
  const [openGroup, setOpenGroup] = useState<string | null>(null);
  const navRef = useRef<HTMLElement>(null);

  useEffect(() => {
    setOpenGroup(null);
  }, [location.pathname, location.search]);

  useEffect(() => {
    if (!openGroup) return;
    const onPointerDown = (e: MouseEvent) => {
      if (navRef.current && !navRef.current.contains(e.target as Node)) {
        setOpenGroup(null);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpenGroup(null);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [openGroup]);

  const isItemActive = (to: string) =>
    to === "/"
      ? location.pathname === "/"
      : location.pathname === to || location.pathname.startsWith(`${to}/`);
  const drawerRef = useRef<HTMLDivElement>(null);
  const closeDrawer = useCallback(() => setSidebarOpen(false), [setSidebarOpen]);
  useDialogA11y(sidebarOpen, drawerRef, closeDrawer);

  if (!sidebarOpen) return null;

  return (
    <div className="fixed inset-0 z-50 md:hidden">
      <div
        className="absolute inset-0 bg-black/50"
        role="presentation"
        onClick={() => setSidebarOpen(false)}
      />

      <div
        ref={drawerRef}
        role="dialog"
        aria-modal="true"
        aria-label="Navigation menu"
        tabIndex={-1}
        className="absolute inset-y-0 left-0 w-72 bg-dark-950 border-r border-dark-600 flex flex-col overflow-y-auto focus:outline-none"
      >
        <div className="flex items-center justify-between px-4 py-4 border-b border-dark-600">
          <Link
            to="/"
            onClick={() => setSidebarOpen(false)}
            className="flex items-center gap-2"
          >
            <BrandMark />
          </Link>
          <button
            type="button"
            onClick={() => setSidebarOpen(false)}
            className="p-1.5 text-dark-200 hover:text-dark-50 rounded-lg"
            aria-label="Close navigation"
          >
            <Icon name="close" className="w-5 h-5" />
          </button>
        </div>

        {!isDesktop && servers.length > 1 && (
          <div className="px-4 pt-3">
            <select
              aria-label="Select server"
              value={activeServer?.id || ""}
              onChange={(e) => {
                setActiveServerId(e.target.value);
                setSidebarOpen(false);
                navigate("/");
              }}
              className="w-full px-3 py-2 rounded-md bg-dark-800 border border-dark-600 text-xs text-dark-200 outline-none"
            >
              {servers.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          </div>
        )}

        <nav aria-label="Mobile navigation" className="flex-1 px-3 py-4">
          {visibleGroups.map((group, gi) => (
            <div
              key={group.key}
              className={gi > 0 ? "mt-4 pt-4 border-t border-dark-700" : ""}
            >
              <p className="px-3 pb-2 text-[10px] font-bold uppercase tracking-widest text-dark-400">
                {group.label}
              </p>
              <div className="space-y-0.5">
                {group.items.map((item) => (
                  <NavLink
                    key={item.to}
                    to={item.to}
                    end={item.to === "/"}
                    onClick={() => setSidebarOpen(false)}
                    className={({ isActive }) =>
                      `flex items-center gap-3 px-3 py-2.5 text-sm rounded-md transition-colors ${
                        isActive
                          ? "bg-rust-500/10 text-rust-400 font-medium"
                          : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/30"
                      }`
                    }
                  >
                    <Icon name={item.iconName} className="w-5 h-5" />
                    <span>{item.label}</span>
                    {item.to === "/monitoring" && (firingCount > 0 || incidentCount > 0) && (
                      <span className="ml-auto flex items-center gap-1">
                        {firingCount > 0 && (
                          <span
                            title={`${firingCount} firing alert${firingCount === 1 ? "" : "s"}`}
                            className="px-1.5 py-0.5 text-[10px] font-bold bg-danger-500 text-white rounded-full"
                          >
                            {badgeCount(firingCount)}
                          </span>
                        )}
                        {incidentCount > 0 && (
                          <span
                            title={`${incidentCount} open incident${incidentCount === 1 ? "" : "s"}`}
                            className="px-1.5 py-0.5 text-[10px] font-bold bg-warn-500 text-dark-900 rounded-full"
                          >
                            {badgeCount(incidentCount)}
                          </span>
                        )}
                      </span>
                    )}
                  </NavLink>
                ))}
              </div>
            </div>
          ))}
        </nav>

        <div className="px-4 py-3 border-t border-dark-600">
          <div className="flex items-center justify-between mb-2">
            <div className="min-w-0">
              <p className="text-sm font-medium text-dark-100 truncate">{user.email}</p>
              <p className="text-xs text-dark-400 capitalize">{user.role}</p>
            </div>
            <button
              type="button"
              onClick={logout}
              className="p-2 text-dark-300 hover:text-dark-100 hover:bg-dark-700/30 rounded-md transition-colors"
              title="Logout"
              aria-label="Logout"
            >
              <Icon name="logout" className="w-5 h-5" />
            </button>
          </div>
          <div className="pt-2 border-t border-dark-700/40 flex items-center justify-between text-[11px]">
            <span className="font-mono text-dark-300 font-medium">
              {branding.hideBranding ? `v${PANEL_VERSION}` : `${branding.panelName} v${PANEL_VERSION}`}
            </span>
            {!isDesktop && canSeeHealth && (
              <Link
                to="/system"
                onClick={() => setSidebarOpen(false)}
                className="text-[10px] text-dark-400 hover:text-rust-400 transition-colors font-mono"
              >
                Updates
              </Link>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

export default AtlasTopbarChrome;
