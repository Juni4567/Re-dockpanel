import { useState, type FocusEvent } from "react";
import { NavLink, Link, useNavigate } from "react-router-dom";
import { useLayoutState, badgeCount } from "../hooks/useLayoutState";
import { useServer } from "../context/ServerContext";
import { useBranding } from "../context/BrandingContext";
import { Icon } from "../data/icons";
import LayoutSwitcher from "./LayoutSwitcher";
import { PANEL_VERSION } from "../constants";
import { isDesktopApp } from "../utils/desktop";

export function GlassSidebarChrome({ flatNav }: { flatNav: boolean }) {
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
  const isLight = theme === "clean" || theme === "arctic";
  const isDesktop = isDesktopApp();
  const branding = useBranding();
  const { servers, activeServer, setActiveServerId } = useServer();
  const navigate = useNavigate();

  const [hovered, setHovered] = useState(false);
  const [focusedWithin, setFocusedWithin] = useState(false);
  const [pinned, setPinned] = useState(
    () => localStorage.getItem("dp-glass-pinned") === "true"
  );

  const togglePin = () => {
    setPinned((prev) => {
      const next = !prev;
      localStorage.setItem("dp-glass-pinned", String(next));
      return next;
    });
  };

  const handleBlur = (e: FocusEvent<HTMLElement>) => {
    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
      setFocusedWithin(false);
    }
  };

  const expanded = hovered || focusedWithin || pinned;

  return (
    <>
      {sidebarOpen && (
        <div
          className="fixed inset-0 bg-black/50 z-40 md:hidden"
          role="presentation"
          onClick={() => setSidebarOpen(false)}
        />
      )}

      <aside
        onMouseEnter={() => setHovered(true)}
        onMouseLeave={() => setHovered(false)}
        onFocus={() => setFocusedWithin(true)}
        onBlur={handleBlur}
        className={[
          "fixed inset-y-0 left-0 z-50 flex flex-col shrink-0",
          "bg-dark-950/80 backdrop-blur-xl border-r border-dark-600/30 text-dark-50",
          "transition-all duration-200 ease-in-out overflow-hidden",
          expanded ? "md:w-56" : "md:w-16",
          sidebarOpen ? "w-56 translate-x-0" : "-translate-x-full",
          "md:relative md:translate-x-0",
        ].join(" ")}
      >
        {/* Logo + pin/close */}
        <div className="px-3 py-4 flex items-center gap-3 border-b border-dark-600/30">
          <Link
            to="/"
            className="flex items-center gap-3 min-w-0 hover:opacity-90 transition-opacity"
          >
            {branding.logoUrl ? (
              <img
                src={branding.logoUrl}
                alt={branding.panelName}
                className="h-8 w-auto max-w-[140px] object-contain shrink-0"
              />
            ) : (
              <>
                <div className="w-8 h-8 bg-rust-500 rounded-lg flex items-center justify-center shrink-0">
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
                  <span className="text-base font-semibold whitespace-nowrap overflow-hidden">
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
            )}
          </Link>

          {/* Desktop click-to-pin toggle for touch/keyboard users */}
          {(expanded || pinned) && (
            <button
              type="button"
              onClick={togglePin}
              aria-pressed={pinned}
              aria-label={pinned ? "Unpin sidebar" : "Pin sidebar open"}
              title={pinned ? "Unpin sidebar" : "Pin sidebar open"}
              className={`hidden md:inline-flex ml-auto p-1 rounded-md transition-colors shrink-0 ${
                pinned
                  ? "text-rust-400 bg-rust-500/15"
                  : "text-dark-400 hover:text-dark-100 hover:bg-dark-800/60"
              }`}
            >
              <svg
                className="w-4 h-4"
                fill="none"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth={1.75}
                aria-hidden="true"
              >
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  d={pinned ? "M15.75 19.5L8.25 12l7.5-7.5" : "M8.25 4.5l7.5 7.5-7.5 7.5"}
                />
              </svg>
            </button>
          )}

          {/* Close button (mobile only) */}
          <button
            type="button"
            onClick={() => setSidebarOpen(false)}
            className="ml-auto p-1.5 text-dark-200 hover:text-dark-50 md:hidden rounded-lg shrink-0"
            aria-label="Close sidebar"
          >
            <Icon name="close" className="w-5 h-5" />
          </button>
        </div>

        {/* Search shortcut */}
        <div
          className={[
            "px-3 pt-3 pb-1 transition-opacity duration-200",
            expanded || sidebarOpen
              ? "opacity-100"
              : "opacity-0 h-0 overflow-hidden md:h-0 md:py-0",
          ].join(" ")}
        >
          <button
            type="button"
            onClick={() =>
              window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true }))
            }
            className="w-full flex items-center gap-2 px-3 py-2 rounded-lg bg-dark-800/30 border border-dark-600/30 text-sm text-dark-300 hover:text-dark-100 hover:border-dark-400/50 transition-colors outline-none focus-visible:ring-2 focus-visible:ring-rust-500"
          >
            <Icon name="search" className="w-4 h-4 shrink-0" />
            <span className="flex-1 text-left whitespace-nowrap overflow-hidden">Search...</span>
            <kbd className="text-[10px] px-1.5 py-0.5 border border-dark-500/50 rounded bg-dark-700/50 shrink-0">
              Ctrl K
            </kbd>
          </button>
        </div>

        {/* Server selector (cloud only, expanded only) */}
        {!isDesktop && servers.length > 1 && (expanded || sidebarOpen) && (
          <div className="px-3 pt-2">
            <select
              aria-label="Select server"
              value={activeServer?.id || ""}
              onChange={(e) => {
                setActiveServerId(e.target.value);
                setSidebarOpen(false);
                navigate("/");
              }}
              className="w-full px-3 py-2 rounded-lg bg-dark-800/50 border border-dark-600/30 text-sm text-dark-200 outline-none"
            >
              {servers.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          </div>
        )}

        {/* Nav */}
        <nav
          aria-label="Main navigation"
          className="flex-1 px-2 pt-4 overflow-y-auto overflow-x-hidden sidebar-scroll-fade"
        >
          {flatNav ? (
            <div className="space-y-0.5">
              {visibleGroups
                .flatMap((g) => g.items)
                .map((item) => (
                  <NavLink
                    key={item.to}
                    to={item.to}
                    end={item.to === "/"}
                    onClick={() => setSidebarOpen(false)}
                  >
                    {({ isActive }) => (
                      <div
                        title={!expanded && !sidebarOpen ? item.label : undefined}
                        className={[
                          `flex items-center py-2.5 rounded-lg transition-all ${
                            expanded || sidebarOpen ? "gap-3 px-3" : "justify-center px-0"
                          }`,
                          isActive
                            ? "bg-rust-500/10 text-rust-400 border-l-2 border-rust-500 ml-0.5"
                            : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/30",
                        ].join(" ")}
                      >
                        <div
                          className={`shrink-0 flex items-center justify-center transition-all duration-200 ${
                            expanded || sidebarOpen ? "w-5 h-5" : "w-7 h-7"
                          }`}
                        >
                          <Icon
                            name={item.iconName}
                            className={`transition-all duration-200 ${
                              expanded || sidebarOpen ? "w-[19px] h-[19px]" : "w-6 h-6"
                            }`}
                          />
                        </div>
                        {(expanded || sidebarOpen) && (
                          <span className="text-sm whitespace-nowrap overflow-hidden">
                            {item.label}
                          </span>
                        )}
                        {item.to === "/monitoring" && (firingCount > 0 || incidentCount > 0) && (
                          <span className="ml-auto flex items-center gap-1">
                            {firingCount > 0 && (
                              <span
                                title={`${firingCount} firing alert${firingCount === 1 ? "" : "s"}`}
                                className="px-1.5 py-0.5 text-xs font-bold bg-danger-500 text-white rounded-full min-w-[20px] text-center shrink-0"
                              >
                                {badgeCount(firingCount)}
                              </span>
                            )}
                            {incidentCount > 0 && (
                              <span
                                title={`${incidentCount} open incident${incidentCount === 1 ? "" : "s"}`}
                                className="px-1.5 py-0.5 text-xs font-bold bg-warn-500 text-dark-900 rounded-full min-w-[20px] text-center shrink-0"
                              >
                                {badgeCount(incidentCount)}
                              </span>
                            )}
                          </span>
                        )}
                      </div>
                    )}
                  </NavLink>
                ))}
            </div>
          ) : (
            visibleGroups.map((group, gi) => (
              <div key={group.key} className={gi > 0 ? "mt-5" : ""}>
                <div
                  className={[
                    "px-3 pb-1.5 text-[10px] text-dark-400 uppercase tracking-widest whitespace-nowrap overflow-hidden transition-opacity duration-200",
                    expanded || sidebarOpen ? "opacity-100" : "opacity-0",
                  ].join(" ")}
                >
                  {group.label}
                </div>

                <div className="space-y-0.5">
                  {group.items.map((item) => (
                    <NavLink
                      key={item.to}
                      to={item.to}
                      end={item.to === "/"}
                      onClick={() => setSidebarOpen(false)}
                    >
                      {({ isActive }) => (
                        <div
                          title={!expanded && !sidebarOpen ? item.label : undefined}
                          className={[
                            `flex items-center py-2.5 rounded-lg transition-all ${
                              expanded || sidebarOpen ? "gap-3 px-3" : "justify-center px-0"
                            }`,
                            isActive
                              ? "bg-rust-500/10 text-rust-400 border-l-2 border-rust-500 ml-0.5"
                              : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/30",
                          ].join(" ")}
                        >
                          <div
                            className={`shrink-0 flex items-center justify-center transition-all duration-200 ${
                              expanded || sidebarOpen ? "w-5 h-5" : "w-7 h-7"
                            }`}
                          >
                            <Icon
                              name={item.iconName}
                              className={`transition-all duration-200 ${
                                expanded || sidebarOpen ? "w-[19px] h-[19px]" : "w-6 h-6"
                              }`}
                            />
                          </div>
                          {(expanded || sidebarOpen) && (
                            <span className="text-sm whitespace-nowrap overflow-hidden">
                              {item.label}
                            </span>
                          )}
                          {item.to === "/monitoring" && (firingCount > 0 || incidentCount > 0) && (
                            <span className="ml-auto flex items-center gap-1">
                              {firingCount > 0 && (
                                <span
                                  title={`${firingCount} firing alert${firingCount === 1 ? "" : "s"}`}
                                  className="px-1.5 py-0.5 text-xs font-bold bg-danger-500 text-white rounded-full min-w-[20px] text-center shrink-0"
                                >
                                  {badgeCount(firingCount)}
                                </span>
                              )}
                              {incidentCount > 0 && (
                                <span
                                  title={`${incidentCount} open incident${incidentCount === 1 ? "" : "s"}`}
                                  className="px-1.5 py-0.5 text-xs font-bold bg-warn-500 text-dark-900 rounded-full min-w-[20px] text-center shrink-0"
                                >
                                  {badgeCount(incidentCount)}
                                </span>
                              )}
                            </span>
                          )}
                        </div>
                      )}
                    </NavLink>
                  ))}
                </div>
              </div>
            ))
          )}
        </nav>

        {/* Footer */}
        <div className="px-2 py-3 border-t border-dark-600/30">
          {!expanded && !sidebarOpen && (
            <div className="flex flex-col items-center gap-2">
              <button
                type="button"
                onClick={togglePin}
                aria-label="Expand and pin sidebar"
                title="Expand and pin sidebar"
                className="p-1 text-dark-400 hover:text-dark-100 rounded"
              >
                <svg
                  className="w-4 h-4"
                  fill="none"
                  viewBox="0 0 24 24"
                  stroke="currentColor"
                  strokeWidth={1.75}
                >
                  <path
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    d="M8.25 4.5l7.5 7.5-7.5 7.5"
                  />
                </svg>
              </button>
              {canSeeHealth && (
                <div
                  className={[
                    "w-2.5 h-2.5 rounded-full shrink-0",
                    apiHealthy === null
                      ? "bg-dark-400"
                      : apiHealthy
                      ? "bg-rust-500"
                      : "bg-danger-500 animate-pulse",
                  ].join(" ")}
                  title={
                    apiHealthy === null
                      ? "Checking..."
                      : apiHealthy
                      ? "All systems OK"
                      : "Health issue"
                  }
                />
              )}
              <span className="text-[9px] font-mono text-dark-400" title={`v${PANEL_VERSION}`}>
                v{PANEL_VERSION.slice(0, 5)}
              </span>
            </div>
          )}

          {(expanded || sidebarOpen) && (
            <div>
              <div className="flex items-center gap-3 px-3 py-2 rounded-lg hover:bg-dark-800/50 transition-colors group">
                <div className="w-8 h-8 rounded-full bg-dark-700 flex items-center justify-center shrink-0">
                  <span className="text-xs font-bold text-dark-200 uppercase">
                    {user.email?.charAt(0) || "?"}
                  </span>
                </div>
                <div className="flex-1 min-w-0">
                  <p className="text-sm font-medium truncate">{user.email}</p>
                  <p className="text-[11px] text-dark-400 capitalize">{user.role}</p>
                </div>
                <button
                  type="button"
                  onClick={logout}
                  className="p-1.5 text-dark-400 hover:text-dark-100 rounded-lg transition-colors opacity-80 group-hover:opacity-100 shrink-0"
                  title="Logout"
                  aria-label="Logout"
                >
                  <Icon name="logout" className="w-4 h-4" />
                </button>
              </div>

              <div className="flex items-center justify-between px-3 mt-2">
                <div className="flex items-center gap-2">
                  {canSeeHealth && (
                    <>
                      <div
                        className={[
                          "w-1.5 h-1.5 rounded-full shrink-0",
                          apiHealthy === null
                            ? "bg-dark-400"
                            : apiHealthy
                            ? "bg-rust-500"
                            : "bg-danger-500 animate-pulse",
                        ].join(" ")}
                      />
                      <span className="text-[10px] text-dark-400">
                        {apiHealthy === null
                          ? "Checking..."
                          : apiHealthy
                          ? "Connected"
                          : "Disconnected"}
                      </span>
                    </>
                  )}
                </div>
                <div className="flex items-center gap-1">
                  <Link
                    to="/notifications"
                    className="relative p-1.5 text-dark-400 hover:text-dark-200 transition-colors rounded shrink-0"
                    title={
                      notifCount > 0
                        ? `${notifCount} unread notification${notifCount === 1 ? "" : "s"}`
                        : "Notifications"
                    }
                    aria-label="Notifications"
                  >
                    <svg
                      className="w-3.5 h-3.5"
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
                  <LayoutSwitcher variant={isLight ? "light" : "dark"} compact />
                  <button
                    type="button"
                    onClick={cycleTheme}
                    className="p-1.5 text-dark-400 hover:text-dark-200 transition-colors rounded shrink-0"
                    title={`Theme: ${theme}`}
                    aria-label="Cycle theme"
                  >
                    <svg
                      className="w-3.5 h-3.5"
                      fill="none"
                      viewBox="0 0 24 24"
                      stroke="currentColor"
                      strokeWidth={1.5}
                    >
                      <path
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        d="M4.098 19.902a3.75 3.75 0 0 0 5.304 0l6.401-6.402M6.75 21A3.75 3.75 0 0 1 3 17.25V4.125C3 3.504 3.504 3 4.125 3h5.25c.621 0 1.125.504 1.125 1.125v4.072M6.75 21a3.75 3.75 0 0 0 3.75-3.75V8.197M6.75 21h13.125c.621 0 1.125-.504 1.125-1.125v-5.25c0-.621-.504-1.125-1.125-1.125h-4.072M10.5 8.197l2.88-2.88c.438-.439 1.15-.439 1.59 0l3.712 3.713c.44.44.44 1.152 0 1.59l-2.88 2.88M6.75 17.25h.008v.008H6.75v-.008Z"
                      />
                    </svg>
                  </button>
                </div>
              </div>

              <div className="px-3 pt-2 mt-2 border-t border-dark-600/30 flex items-center justify-between text-[11px]">
                <span className="font-mono text-dark-300 font-medium">
                  {branding.hideBranding
                    ? `v${PANEL_VERSION}`
                    : `${branding.panelName} v${PANEL_VERSION}`}
                </span>
                {!isDesktop && canSeeHealth && (
                  <Link
                    to="/system"
                    className="text-[10px] text-dark-400 hover:text-rust-400 transition-colors font-mono"
                  >
                    Updates
                  </Link>
                )}
              </div>
            </div>
          )}
        </div>
      </aside>
    </>
  );
}

export function GlassMobileHeaderChrome() {
  const { setSidebarOpen } = useLayoutState();
  const branding = useBranding();

  return (
    <div className="sticky top-0 z-30 flex items-center gap-3 px-4 py-3 bg-dark-900/80 backdrop-blur-lg border-b border-dark-600/30 md:hidden shrink-0">
      <button
        type="button"
        onClick={() => setSidebarOpen(true)}
        className="p-2 text-dark-300 hover:text-dark-50 hover:bg-dark-700/30 rounded-lg"
        aria-label="Open sidebar"
      >
        <Icon name="hamburger" className="w-6 h-6" />
      </button>
      <span className="text-base font-semibold">
        {branding.hideBranding ? (
          ""
        ) : branding.panelName === "DockPanel" ? (
          <>
            <span className="text-rust-400">Re-Dock</span>
            <span className="text-dark-50">Panel</span>
          </>
        ) : (
          <span className="text-dark-50">{branding.panelName}</span>
        )}
      </span>
    </div>
  );
}

export default GlassSidebarChrome;
